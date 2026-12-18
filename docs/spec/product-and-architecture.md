# PulseHook — Especificação de Produto e Arquitetura de Sistema

**Versão:** 1.0 (PRD + RFC Técnico)  
**Domínio:** Suíte de Observabilidade de Uptime, Motor Resiliente de Webhooks e Governança Multi-Tenant (RBAC)  
**Objetivo do Projeto:** Referência de engenharia Full-Stack orientada a problemas reais de produção (resiliência, concorrência, segurança, observabilidade e controle de acesso).

---

## 1. Visão Geral e Tese de Produto

### 1.1 O Problema Real
Equipes de desenvolvimento frequentemente sofrem com dois problemas que vivem separados, mas são parte da mesma dor operacional:

1. **Cegueira de disponibilidade e falsos positivos:** Saber que uma API caiu apenas quando o cliente reclama — ou, no extremo oposto, receber dezenas de alertas falsos por oscilações momentâneas de rede (*flapping*).
2. **Frágil entrega de eventos (Webhooks):** Quando o sistema dispara um alerta ou notificação para um serviço externo (Slack, Discord, ERP, automação interna) e o destino está fora do ar ou lento, o evento simplesmente se perde. Não há fila, retentativa controlada, assinatura criptográfica, histórico inspecionável nem botão de *replay*.

### 1.2 A Solução (PulseHook)
O **PulseHook** unifica três pilares complementares em uma única plataforma multi-tenant:

1. **Monitoramento Ativo (Uptime & Latência):** Executa *health checks* HTTP/HTTPS periódicos, mede latência detalhada, aplica proteção contra *flapping*, gerencia o ciclo de vida de incidentes e publica uma **Status Page** acessível externamente.
2. **Motor Resiliente de Webhooks:** Transforma mudanças de estado de monitores e incidentes em eventos estruturados, entregues de forma assíncrona com assinatura **HMAC-SHA256**, *retry* com *exponential backoff + jitter*, *Dead-Letter Queue* (DLQ), *circuit breaker* e **inspetor visual com replay manual ou em lote**.
3. **Governança e Segurança (Multi-Tenant + RBAC + Audit Log):** Isola organizações e ambientes (`dev`, `staging`, `prod`), controla ações por papel (`Owner`, `Admin`, `Developer`, `Viewer`), protege contra ataques **SSRF** e registra uma trilha de auditoria imutável de toda operação crítica.

### 1.3 Não-Objetivos (Out of Scope)
Definir fronteiras explícitas evita *scope creep* e mantém a arquitetura limpa:

- Não é uma plataforma de APM, *distributed tracing* (OpenTelemetry) ou agregação de logs de aplicação.
- Não executa testes sintéticos em navegador real (Playwright/Puppeteer) na v1 — o foco são requisições HTTP/HTTPS e validação de resposta/TLS.
- Não substitui um *message broker* genérico de alto volume (Kafka/RabbitMQ) para tráfego interno de microsserviços; o foco são webhooks externos de eventos de observabilidade e negócio.
- Não inclui cobrança real com gateway de pagamento (o projeto é focado em excelência de engenharia e portfólio).

---

## 2. Personas, Multi-Tenancy e Matriz RBAC

### 2.1 Quem Usa o Sistema

| Persona | Contexto de Uso | Principais Dores Resolvidas |
| :--- | :--- | :--- |
| **Tech Lead / Engenheiro de Plataforma** | Administra a organização, define ambientes, chaves de API e regras de segurança | Garante que apenas pessoas autorizadas alterem monitores de produção e audita mudanças críticas |
| **Desenvolvedor Backend / Full-Stack** | Cadastra endpoints de API, configura webhooks e depura integrações | Inspeciona *payloads*, testa assinatura HMAC e faz *replay* de webhooks falhos sem precisar reproduzir o erro |
| **SRE / Suporte de Plantão** | Acompanha incidentes ativos e atualiza a comunicação com usuários | Recebe alertas confiáveis sem *flapping*, reconhece incidentes (*ack*) e publica atualizações na Status Page |
| **Cliente Final / Stakeholder** | Acessa a Status Page pública sem precisar de conta | Consulta rapidamente se um serviço está operacional, degradado ou em manutenção e vê o histórico de 90 dias |

### 2.2 Hierarquia de Isolamento (Multi-Tenant)
Todo recurso operacional pertence estritamente a uma **Organização** e a um **Ambiente**:

- `Organization` (tenant raiz; possui slug público, membros, audit logs e limites)
  - `Environment` (`production`, `staging`, `development`)
    - `Monitor` (URL monitorada, regras de check e alertas)
    - `Incident` (gerado automaticamente a partir de um monitor)
    - `WebhookEndpoint` (URL de destino, segredo HMAC e filtros de evento)
    - `ApiKey` (chave programática escopada por ambiente e permissão)

### 2.3 Matriz de Permissões (RBAC)

| Ação / Recurso | Owner | Admin | Developer | Viewer |
| :--- | :---: | :---: | :---: | :---: |
| Excluir organização ou transferir propriedade | Sim | Não | Não | Não |
| Gerenciar membros e alterar papéis (exceto Owner) | Sim | Sim | Não | Não |
| Criar, editar ou pausar monitores (`dev` / `staging`) | Sim | Sim | Sim | Não |
| Criar, editar ou excluir monitores (`production`) | Sim | Sim | Somente editar/pausar | Não |
| Reconhecer (*ack*) e publicar updates em incidentes | Sim | Sim | Sim | Não |
| Criar/editar Webhook Endpoints | Sim | Sim | Sim | Não |
| Visualizar ou rotacionar segredo HMAC de Webhook | Sim | Sim | Não | Não |
| Inspecionar entregas de Webhook (headers/body) | Sim | Sim | Sim | Somente leitura (headers mascarados) |
| Disparar Replay manual ou em lote de Webhooks | Sim | Sim | Sim | Não |
| Gerenciar API Keys do ambiente | Sim | Sim | Apenas próprias | Não |
| Consultar Audit Log completo | Sim | Sim | Não | Não |
| Configurar Status Page pública | Sim | Sim | Não | Não |

### 2.4 Estratégia de Autenticação
- **Usuários humanos:** Sessão autenticada via JWT de curta duração + *Refresh Token* seguro (HttpOnly cookie ou Supabase Auth), sempre resolvendo `organization_id` e `role` no backend a partir da tabela `organization_members` (nunca confiando em claims mutáveis do cliente).
- **Integrações via API:** Header `Authorization: Bearer ph_live_<random>`. A chave em texto puro é exibida **uma única vez** na criação; o banco armazena apenas `key_prefix` (para identificação visual) e `key_hash` (SHA-256).

---

## 3. Especificação Detalhada de Funcionalidades

### 3.1 Módulo 1 — Monitoramento de Uptime, Latência e Incidentes

#### Configuração de Monitores
- **Alvo:** URL HTTP/HTTPS validada contra lista de bloqueio SSRF.
- **Método e Payload:** `GET`, `HEAD` ou `POST`, com *headers* customizados (ex.: `X-Health-Token`, armazenados criptografados em repouso) e body opcional.
- **Cadência:** Intervalo configurável (`30s`, `60s`, `5m`, `15m`) e timeout rígido (padrão `10s`, máximo `15s`).
- **Critérios de Sucesso (Assertions):**
  - Faixa de status HTTP esperada (padrão `200–299`, customizável).
  - Verificação opcional de substring ou campo JSON no corpo da resposta.
  - Limiar de degradação de latência (ex.: resposta > `1500ms` marca como `DEGRADED`, sem necessariamente derrubar como `DOWN`).
- **Monitoramento de TLS:** Verifica validade do certificado SSL e gera evento `cert.expiring` quando restarem `14` ou `7` dias.

#### Regra de Anti-Flapping (Confirmação de Estado)
Para evitar falsos positivos causados por perda pontual de pacotes:
- `failure_threshold` (padrão `2`): O monitor só transita de `UP` para `DOWN` e abre incidente após `2` falhas consecutivas. Uma falha isolada mantém o status em `SOFT_FAIL` (registrado no histórico, sem disparar alerta).
- `recovery_threshold` (padrão `2`): O incidente só é resolvido automaticamente após `2` sucessos consecutivos, evitando o efeito "cai-volta-cai".

#### Métricas e Gestão de Incidentes
- Cálculo de **Uptime %** em janelas móveis (`24h`, `7d`, `30d`, `90d`).
- Cálculo de percentis de latência (**p50, p95, p99**) e média por período.
- Timeline de incidente contendo: abertura automática com causa-raiz (timeout, DNS error, HTTP 503, assertion failed), reconhecimento humano (*Acknowledged by X*), atualizações manuais visíveis na Status Page e resolução automática com cálculo de **MTTR** (*Mean Time To Recovery*).

### 3.2 Módulo 2 — Motor Resiliente de Webhooks e Replay

#### Catálogo de Eventos
| Evento | Gatilho |
| :--- | :--- |
| `incident.opened` | Monitor atinge `failure_threshold` e abre novo incidente |
| `incident.acknowledged` | Membro da equipe assume o incidente |
| `incident.updated` | Nova atualização manual publicada na timeline |
| `incident.resolved` | Monitor atinge `recovery_threshold` e fecha o incidente |
| `monitor.degraded` | Latência excede o limiar configurado por `N` checks seguidos |
| `cert.expiring` | Certificado TLS vence em 14 ou 7 dias |
| `webhook.test` | Disparo manual de teste a partir do painel |

#### Envelope Padrão de Payload
```json
{
  "event_id": "evt_01J9X7K2M8P4Q6R9S2T5V8W1Y3",
  "type": "incident.opened",
  "api_version": "2026-01-01",
  "occurred_at": "2026-12-18T11:42:10Z",
  "organization_id": "org_01J9X0...",
  "environment": "production",
  "data": {
    "incident_id": "inc_01J9X7...",
    "monitor_id": "mon_01J8A2...",
    "monitor_name": "Checkout API",
    "target_url": "https://api.exemplo.com/health",
    "reason": "HTTP 503 Service Unavailable",
    "consecutive_failures": 2,
    "latency_ms": 412
  }
}
```

#### Assinatura Criptográfica (HMAC-SHA256) e Rotação de Segredos
Cada tentativa de entrega envia os seguintes headers:
- `X-PulseHook-Delivery-Id`: UUID único da entrega (usado pelo receptor para garantir idempotência).
- `X-PulseHook-Event`: Tipo do evento (ex.: `incident.opened`).
- `X-PulseHook-Timestamp`: Unix timestamp em segundos do momento do envio.
- `X-PulseHook-Signature`: `t=<timestamp>,v1=<hmac_sha256_hex>` calculado sobre `"<timestamp>.<raw_body>"`.

**Rotação sem downtime:** Ao rotacionar o segredo de um endpoint, o segredo anterior permanece ativo por um *grace period* configurável (padrão `24h`). Durante essa janela, o header envia duas assinaturas (`v1=<nova>,v1=<anterior>`), permitindo que o consumidor atualize sua variável de ambiente sem rejeitar eventos válidos.

#### Política de Retentativas, Circuit Breaker e Replay
- **Critério de sucesso:** Qualquer resposta HTTP `2xx` recebida dentro do timeout de `10s`. Redirects (`3xx`) **não** são seguidos automaticamente por segurança.
- **Exponential Backoff com Jitter:** Até `6` tentativas automáticas após a primeira falha:
  1. Tentativa 1: imediata (`0s`)
  2. Tentativa 2: `10s` (+ jitter ±20%)
  3. Tentativa 3: `30s` (+ jitter ±20%)
  4. Tentativa 4: `2m` (+ jitter ±20%)
  5. Tentativa 5: `10m` (+ jitter ±20%)
  6. Tentativa 6: `1h` (+ jitter ±20%)
  7. Tentativa 7: `6h` (+ jitter ±20%) → falha final move para **DLQ (`dead_letter`)**.
- **Circuit Breaker:** Se um endpoint acumular `25` entregas consecutivas em `dead_letter` dentro de `24h`, o endpoint é marcado como `auto_disabled` para evitar desperdício de recursos, gerando notificação interna ao `Admin`.
- **Inspetor & Replay:** Cada tentativa guarda status HTTP, latência, headers enviados/recebidos (com tokens sensíveis mascarados) e corpo da resposta truncado em `64 KB`. Usuários com permissão podem disparar **Replay individual** ou **Bulk Replay** (ex.: reenviar todas as entregas falhas das últimas 4 horas após corrigir o servidor destino).

#### Modo Demo Interativo (Diferencial de Portfólio)
Para que recrutadores testem o sistema em 30 segundos sem precisar levantar um servidor próprio, a aplicação expõe um **Chaos Receiver** interno (`/api/demo/receiver/:mode`):
- `/healthy`: responde `200 OK` em ~80ms e valida a assinatura HMAC ao vivo.
- `/flaky`: falha com `503` nas 2 primeiras tentativas e responde `200 OK` na 3ª (demonstrando o *backoff* e recuperação em tempo real).
- `/slow`: simula latência de `2.5s` (acionando estado `DEGRADED`).
- `/down`: retorna `500` continuamente até cair na DLQ, permitindo testar o botão de **Replay** após alternar o modo para `/healthy`.

### 3.3 Módulo 3 — Status Page Pública
- Rota pública `/status/:org_slug` sem necessidade de autenticação.
- Exibe status global consolidado ("Todos os sistemas operacionais", "Degradação parcial", "Incidente ativo"), barras diárias dos últimos 90 dias por monitor público e histórico de incidentes.
- **Proteção contra carga:** Resposta cacheada com `Cache-Control: public, s-maxage=30, stale-while-revalidate=60` para suportar picos de acesso exatamente quando um incidente real acontece.

### 3.4 Módulo 4 — Segurança, SSRF e Audit Log
- **Defesa contra SSRF:** Antes de executar qualquer *health check* ou disparo de webhook, o worker resolve o DNS do hostname e rejeita conexões cujo IP resolvido pertença a faixas privadas ou reservadas (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `127.0.0.0/8`, `169.254.0.0/16`, `::1`, `fc00::/7`, `fe80::/10`). A conexão TCP é fixada ao IP validado para evitar ataques de *DNS rebinding*.
- **Audit Log Imutável:** Toda ação de escrita (`CREATE`, `UPDATE`, `DELETE`, `ROTATE_SECRET`, `REPLAY`, `ROLE_CHANGE`) grava uma linha `append-only` com `actor_id`, `actor_type` (`user` ou `api_key`), `action`, `resource_type`, `resource_id`, `ip_address`, `before_state` e `after_state`.

---

## 4. Mapa Completo de Fluxos

### 4.1 Arquitetura de Alto Nível (System Context)

```mermaid
flowchart TB
    subgraph Clients["Clientes e Consumidores"]
        UI["Dashboard Web (React + Vite + TS)"]
        Public["Status Page Publica (/status/:slug)"]
        APIUser["Integracoes Externas (API Key)"]
    end

    subgraph Core["Core Backend (API + Workers)"]
        API["REST API Gateway (Auth + RBAC + Rate Limit)"]
        Scheduler["Check Scheduler (Loop 10s)"]
        CheckWorker["Health Check Workers (Pool HTTP + SSRF Guard)"]
        WebhookWorker["Webhook Delivery Workers (SKIP LOCKED + HMAC)"]
        Chaos["Demo Chaos Receiver (Sandbox Portifolio)"]
    end

    subgraph Data["Camada de Dados e Eventos"]
        PG[("PostgreSQL / Supabase (RLS + Tabelas + Fila)")]
        Cache[("Cache de Borda / Status Page")]
    end

    subgraph External["Servicos Externos"]
        TargetAPI["APIs Monitoradas pelos Usuarios"]
        WebhookDest["Endpoints de Webhook dos Clientes"]
    end

    UI -->|"JWT / HTTPS"| API
    APIUser -->|"Bearer API Key"| API
    Public -->|"GET Cached"| Cache
    Cache -->|"Revalidate 30s"| API

    API --> PG
    Scheduler -->|"Busca monitores vencidos"| PG
    Scheduler --> CheckWorker
    CheckWorker -->|"HTTP Check (SSRF Guard)"| TargetAPI
    CheckWorker -->|"Check demo"| Chaos
    CheckWorker -->|"Grava check + Incident + Enfileira evento"| PG

    WebhookWorker -->|"Claim batch (FOR UPDATE SKIP LOCKED)"| PG
    WebhookWorker -->|"POST assinado HMAC-SHA256"| WebhookDest
    WebhookWorker -->|"POST demo"| Chaos
    WebhookWorker -->|"Atualiza status / Backoff / DLQ"| PG
```

### 4.2 Fluxo End-to-End de Health Check e Anti-Flapping

```mermaid
flowchart TD
    Start["Scheduler seleciona monitores com next_check_at <= NOW()"] --> Claim["Atualiza next_check_at atomicamente (evita check duplicado)"]
    Claim --> SSRF{"Validacao DNS + SSRF OK?"}
    SSRF -->|"Nao (IP privado/bloqueado)"| LogBlocked["Registra check como BLOCKED_SSRF"]
    SSRF -->|"Sim"| Exec["Executa requisicao HTTP (timeout 10s)"]
    Exec --> Eval{"Status HTTP e Assertions OK?"}

    Eval -->|"Sim"| Lat{"Latencia > degraded_threshold?"}
    Lat -->|"Sim"| MarkDeg["Resultado: DEGRADED"]
    Lat -->|"Nao"| MarkUp["Resultado: UP"]

    Eval -->|"Nao (Timeout/DNS/5xx)"| MarkFail["Resultado: FAIL"]

    MarkFail --> IncFail["Incrementa consecutive_failures; zera consecutive_successes"]
    IncFail --> ThreshFail{"consecutive_failures >= failure_threshold?"}
    ThreshFail -->|"Nao"| SoftFail["Mantem estado anterior (Anti-Flapping)"]
    ThreshFail -->|"Sim"| HasInc{"Ja existe incidente OPEN?"}
    HasInc -->|"Sim"| KeepDown["Mantem monitor DOWN"]
    HasInc -->|"Nao"| OpenInc["Transita monitor para DOWN + Cria Incident + Enfileira evento incident.opened"]

    MarkUp --> IncSucc["Incrementa consecutive_successes; zera consecutive_failures"]
    MarkDeg --> IncSucc
    IncSucc --> WasDown{"Monitor estava DOWN?"}
    WasDown -->|"Nao"| UpdateLat["Atualiza metricas de latencia"]
    WasDown -->|"Sim"| ThreshRec{"consecutive_successes >= recovery_threshold?"}
    ThreshRec -->|"Nao"| WaitRec["Aguarda proximo check para confirmar recuperacao"]
    ThreshRec -->|"Sim"| CloseInc["Transita para UP + Fecha Incident (calcula MTTR) + Enfileira incident.resolved"]

    OpenInc --> Persist["Salva check_results no PostgreSQL"]
    CloseInc --> Persist
    SoftFail --> Persist
    KeepDown --> Persist
    UpdateLat --> Persist
    WaitRec --> Persist
    LogBlocked --> Persist
```

### 4.3 Máquina de Estados do Monitor e do Incidente

```mermaid
stateDiagram-v2
    [*] --> UP: Monitor criado e 1o check OK
    UP --> DEGRADED: Latencia > limite por N checks
    DEGRADED --> UP: Latencia normalizada
    UP --> DOWN: Falhas consecutivas >= failure_threshold (Abre Incidente)
    DEGRADED --> DOWN: Falhas consecutivas >= failure_threshold (Abre Incidente)
    DOWN --> UP: Sucessos consecutivos >= recovery_threshold (Fecha Incidente)
    UP --> PAUSED: Usuario pausa monitor
    DEGRADED --> PAUSED: Usuario pausa monitor
    DOWN --> PAUSED: Usuario pausa monitor
    PAUSED --> UP: Usuario retoma monitor (reinicia contadores)
```

### 4.4 Pipeline Resiliente de Entrega de Webhooks, Retry, DLQ e Replay

```mermaid
flowchart TD
    Event["Evento criado (ex: incident.opened)"] --> FanOut["Fan-out: busca webhook_endpoints ativos inscritos no evento"]
    FanOut --> Enqueue["Insere registros em webhook_deliveries com status = pending e next_attempt_at = NOW()"]
    Enqueue --> Claim["Worker faz claim via SELECT ... FOR UPDATE SKIP LOCKED (lease 60s)"]
    Claim --> SSRFCheck{"SSRF Guard: IP destino permitido?"}
    SSRFCheck -->|"Nao"| FailSSRF["Marca tentativa como FAILED_SSRF (sem retry)"]
    SSRFCheck -->|"Sim"| Sign["Gera timestamp + assinatura HMAC-SHA256 (suporta dual-secret em rotacao)"]
    Sign --> Send["HTTP POST sem seguir redirects (timeout 10s, limite resposta 64KB)"]
    Send --> Resp{"Resposta HTTP 2xx?"}

    Resp -->|"Sim"| Success["Status = delivered; zera consecutive_failures do endpoint; salva response log"]
    Resp -->|"Nao (4xx/5xx/Timeout)"| RetryCheck{"attempt_count < max_attempts (7)?"}

    RetryCheck -->|"Sim"| Backoff["Calcula proximo atraso (Exponential Backoff + Jitter) e status = retrying"]
    RetryCheck -->|"Nao"| DLQ["Move entrega para status = dead_letter"]

    DLQ --> CB{"Endpoint atingiu 25 falhas seguidas em 24h?"}
    CB -->|"Sim"| Disable["Circuit Breaker: marca endpoint como auto_disabled + alerta Admin"]
    CB -->|"Nao"| EndFail["Aguarda acao humana"]

    EndFail -.->|"Usuario clica Replay no Inspetor"| ManualReplay["Cria nova entrega vinculada ao mesmo event_id (status = pending)"]
    ManualReplay --> Claim
```

### 4.5 Fluxo de Autenticação, Multi-Tenant e RBAC

```mermaid
sequenceDiagram
    participant User as Cliente (Browser ou API)
    participant GW as API Gateway (Rate Limit + Auth)
    participant RBAC as Guardiao RBAC
    participant DB as PostgreSQL (RLS + Audit)

    User->>GW: POST /api/v1/webhooks/:id/replay (JWT ou API Key + Idempotency-Key)
    GW->>GW: Valida Rate Limit (Token Bucket por org/chave)
    GW->>DB: Verifica sessao/hash da API Key e resolve organization_id + role
    alt Credencial invalida ou expirada
        GW-->>User: 401 Unauthorized
    else Credencial valida
        GW->>RBAC: Verifica se role permite acao "webhook:replay" no ambiente alvo
        alt Sem permissao
            RBAC-->>User: 403 Forbidden
        else Autorizado
            RBAC->>DB: Verifica Idempotency-Key (retorna resposta cacheada se repetida)
            DB->>DB: Executa operacao escopada por organization_id (RLS ativo)
            DB->>DB: Insere registro imutavel em audit_logs
            DB-->>User: 202 Accepted (delivery_id enfileirado)
        end
    end
```

---

## 5. Modelagem de Dados (PostgreSQL)

### 5.1 Tabelas Principais e Responsabilidades

| Tabela | Chave / Relação | Campos Críticos | Observações de Engenharia |
| :--- | :--- | :--- | :--- |
| `organizations` | `id (uuid PK)` | `name`, `slug (unique)`, `status_page_enabled`, `created_at` | Raiz do isolamento multi-tenant |
| `organization_members` | `(organization_id, user_id)` | `role` (`owner`, `admin`, `developer`, `viewer`), `invited_by` | Garante no mínimo 1 `owner` por organização via trigger/constraint |
| `api_keys` | `id (uuid PK)` | `organization_id`, `environment`, `name`, `key_prefix`, `key_hash (unique)`, `scopes[]`, `last_used_at`, `revoked_at` | Nunca armazena a chave em texto puro |
| `monitors` | `id (uuid PK)` | `organization_id`, `environment`, `name`, `url`, `method`, `interval_sec`, `timeout_ms`, `expected_status`, `degraded_ms`, `failure_threshold`, `recovery_threshold`, `status`, `consecutive_failures`, `consecutive_successes`, `next_check_at`, `is_public` | `headers_encrypted` criptografado com AES-256-GCM |
| `check_results` | `id (bigint PK)` | `monitor_id`, `checked_at`, `status`, `http_status`, `latency_ms`, `dns_ms`, `tls_ms`, `ttfb_ms`, `error_code`, `error_message` | Alta volumetria; retenção de 30 dias + tabela de rollups diários para 90 dias |
| `monitor_daily_rollups` | `(monitor_id, day)` | `total_checks`, `successful_checks`, `avg_latency_ms`, `p95_latency_ms`, `downtime_seconds` | Alimenta a Status Page de 90 dias sem varrer milhões de linhas |
| `incidents` | `id (uuid PK)` | `organization_id`, `monitor_id`, `status` (`open`, `acknowledged`, `resolved`), `severity`, `opened_at`, `acknowledged_at`, `resolved_at`, `mttr_seconds`, `root_cause` | Índice parcial garante no máximo 1 incidente aberto por monitor |
| `incident_updates` | `id (uuid PK)` | `incident_id`, `author_id`, `message`, `is_public`, `created_at` | Timeline exibida internamente e na Status Page |
| `webhook_endpoints` | `id (uuid PK)` | `organization_id`, `environment`, `url`, `subscribed_events[]`, `secret_encrypted`, `previous_secret_encrypted`, `secret_grace_until`, `status` (`active`, `paused`, `auto_disabled`), `consecutive_dlq_count` | Suporta rotação de segredo sem downtime |
| `webhook_events` | `id (uuid PK)` | `organization_id`, `environment`, `type`, `payload (jsonb)`, `created_at` | Fonte imutável do evento para permitir replays ilimitados |
| `webhook_deliveries` | `id (uuid PK)` | `event_id`, `endpoint_id`, `status` (`pending`, `processing`, `retrying`, `delivered`, `dead_letter`), `attempt_count`, `next_attempt_at`, `locked_until`, `last_http_status`, `last_latency_ms`, `is_replay`, `replayed_from_id` | Fila transacional baseada em PostgreSQL |
| `webhook_delivery_attempts` | `id (bigint PK)` | `delivery_id`, `attempt_number`, `request_headers (jsonb)`, `response_status`, `response_headers (jsonb)`, `response_body_preview`, `latency_ms`, `error_reason`, `attempted_at` | Alimenta o Inspetor visual de cada tentativa |
| `audit_logs` | `id (bigint PK)` | `organization_id`, `actor_id`, `actor_type`, `action`, `resource_type`, `resource_id`, `ip_address`, `before_state (jsonb)`, `after_state (jsonb)`, `created_at` | Append-only; sem `UPDATE` ou `DELETE` pela aplicação |
| `idempotency_keys` | `(organization_id, key)` | `request_hash`, `response_status`, `response_body (jsonb)`, `expires_at` | Expira em 24h; evita duplicidade em retentativas de API |

### 5.2 Índices Críticos de Performance

```sql
-- 1. Scheduler: localizar rapidamente monitores prontos para check
CREATE INDEX idx_monitors_due
  ON monitors (next_check_at)
  WHERE status <> 'paused';

-- 2. Invariante de negocio: no maximo 1 incidente nao-resolvido por monitor
CREATE UNIQUE INDEX uq_one_open_incident_per_monitor
  ON incidents (monitor_id)
  WHERE status IN ('open', 'acknowledged');

-- 3. Fila de Webhooks: claim ultra-rapido apenas de entregas pendentes
CREATE INDEX idx_webhook_deliveries_queue
  ON webhook_deliveries (next_attempt_at)
  WHERE status IN ('pending', 'retrying');

-- 4. Historico recente de checks por monitor
CREATE INDEX idx_check_results_monitor_time
  ON check_results (monitor_id, checked_at DESC);

-- 5. Audit log paginado por organizacao
CREATE INDEX idx_audit_logs_org_time
  ON audit_logs (organization_id, created_at DESC);
```

---

## 6. Contratos de API (REST v1)

Todas as rotas autenticadas exigem o escopo de organização (`/api/v1/orgs/:orgId/...` ou resolvido via API Key), retornam erros no formato **RFC 7807 (`application/problem+json`)** e aplicam paginação **cursor-based** (`?cursor=...&limit=50`) em listagens de alto volume.

| Domínio | Método e Rota | Permissão Mínima | Descrição |
| :--- | :--- | :--- | :--- |
| **Monitores** | `GET /api/v1/monitors` | `Viewer` | Lista monitores filtrados por ambiente e status |
| **Monitores** | `POST /api/v1/monitors` | `Developer` (dev/stg) / `Admin` (prod) | Cria monitor (valida SSRF e gera audit log) |
| **Monitores** | `PATCH /api/v1/monitors/:id` | `Developer` | Atualiza configuração ou pausa/retoma monitor |
| **Monitores** | `GET /api/v1/monitors/:id/metrics` | `Viewer` | Retorna uptime %, p50/p95/p99 e série temporal |
| **Incidentes** | `GET /api/v1/incidents` | `Viewer` | Lista incidentes ativos e histórico |
| **Incidentes** | `POST /api/v1/incidents/:id/ack` | `Developer` | Reconhece incidente e dispara `incident.acknowledged` |
| **Incidentes** | `POST /api/v1/incidents/:id/updates` | `Developer` | Adiciona atualização na timeline e na Status Page |
| **Webhooks** | `POST /api/v1/webhooks` | `Developer` | Cadastra endpoint e retorna segredo HMAC inicial |
| **Webhooks** | `POST /api/v1/webhooks/:id/rotate-secret` | `Admin` | Rotaciona segredo HMAC com *grace period* de 24h |
| **Webhooks** | `POST /api/v1/webhooks/:id/test` | `Developer` | Enfileira evento `webhook.test` imediatamente |
| **Entregas** | `GET /api/v1/deliveries` | `Viewer` | Lista entregas com filtros (status, evento, período) |
| **Entregas** | `GET /api/v1/deliveries/:id` | `Viewer` | Detalhes completos + todas as tentativas no Inspetor |
| **Entregas** | `POST /api/v1/deliveries/:id/replay` | `Developer` | Enfileira replay (suporta `Idempotency-Key`) |
| **Entregas** | `POST /api/v1/deliveries/bulk-replay` | `Developer` | Reenvia lote de entregas em `dead_letter` por filtro |
| **Governança** | `GET /api/v1/audit-logs` | `Admin` | Consulta trilha de auditoria paginada |
| **Público** | `GET /api/v1/public/status/:orgSlug` | Público | Dados consolidados para a Status Page (cacheado) |

---

## 7. Matriz de Edge Cases e Blindagem Contra Furos

Esta tabela documenta as falhas mais comuns em sistemas distribuídos de monitoramento/webhooks e exatamente como o PulseHook as neutraliza:

| Cenário Crítico / Risco | Consequência se Ignorado | Mitigação Arquitetural no PulseHook |
| :--- | :--- | :--- |
| **SSRF / DNS Rebinding** | Atacante cadastra `http://169.254.169.254/latest/meta-data` ou domínio que resolve para `127.0.0.1` para vazar segredos da nuvem | Resolução DNS prévia + bloqueio de CIDRs privados/loopback/link-local + conexão fixada ao IP validado + bloqueio de `3xx` redirects |
| **Worker cai no meio de uma entrega** | Entrega fica presa para sempre em `processing` | Uso de `SELECT ... FOR UPDATE SKIP LOCKED` com campo `locked_until = NOW() + 60s`; um *sweeper* reencaminha jobs cujo lease expirou |
| **Dois workers checam o mesmo monitor simultaneamente** | Contagem dupla de falhas e incidentes duplicados | Claim atômico atualizando `next_check_at` + índice único parcial `uq_one_open_incident_per_monitor` no PostgreSQL |
| **Endpoint de webhook trava ou devolve 500 MB** | Exaustão de memória e *thread pool* do worker | Timeout rígido de `10s` (connect + read) e leitura em *stream* abortada após `64 KB` |
| **Duplicação de entrega na rede (at-least-once)** | Cliente processa o mesmo evento duas vezes | Header imutável `X-PulseHook-Delivery-Id` + documentação clara de consumo idempotente no SDK/docs |
| **Rotação de segredo quebra produção** | Clientes começam a rejeitar assinaturas durante o deploy | Dual-signing no header `X-PulseHook-Signature` durante *grace period* de 24h |
| **Crescimento explosivo de `check_results`** | Banco fica lento e caro em poucos meses | Agregação diária em `monitor_daily_rollups` + job noturno de expurgo de checks brutos com mais de 30 dias |
| **Vazamento entre organizações (IDOR)** | Usuário da Org A lê delivery da Org B trocando UUID na URL | Toda query filtra por `organization_id` do contexto autenticado + Row Level Security (RLS) como segunda barreira |
| **Exclusão do último Owner** | Organização fica órfã sem ninguém para administrar | Verificação transacional que bloqueia downgrade ou remoção se `COUNT(owners) <= 1` |
| **Abuso de API / Replay infinito** | DoS interno no próprio worker | Rate limiting (Token Bucket) por organização e limite máximo de 500 itens por operação de *bulk replay* |

---

## 8. Stack Definitiva, Uso de Rust e Plano de Entrega

### 8.1 A Melhor Stack (Arquitetura Híbrida: React/TS + Rust + PostgreSQL)

Para maximizar o impacto no portfólio Full-Stack e manter o dashboard aberto 24/7 na web com custo zero de infraestrutura, a melhor decisão arquitetural é **separar o front-end web (React + TypeScript) do motor concorrente de API e workers (Rust)**:

| Camada | Tecnologia Escolhida | Por que é a melhor escolha |
| :--- | :--- | :--- |
| **Front-end (Dashboard + Status Page)** | React + Vite + TypeScript + Tailwind CSS + TanStack Query + Recharts | Padrão de mercado em vagas Web/Full-Stack, carregamento instantâneo no navegador, ecossistema maduro para gráficos de latência e zero barreira para recrutadores testarem via link |
| **Back-end (API REST + Workers + Chaos Receiver)** | **Rust** (`Axum` + `Tokio` + `SQLx` + `Reqwest` + `hmac`/`sha2` + `tower-http`) | Binário único compilado, consumo mínimo de memória (~15–30 MB de RAM no free tier), concorrência assíncrona real para disparar centenas de checks/webhooks sem travar e segurança de tipos em tempo de compilação |
| **Banco de Dados & Auth** | PostgreSQL (Supabase) + Supabase Auth (JWT validado via JWKS no Axum) | Dispensa Redis/RabbitMQ na v1 usando `FOR UPDATE SKIP LOCKED`, oferece Row Level Security (RLS) nativo e mantém o stack operacional enxuto |
| **Deploy & Hospedagem** | Cloudflare Pages (Front-end) + Fly.io ou Render (Container Docker Rust ~20 MB) | Status Page e dashboard na edge com HTTPS gratuito; binário Rust em imagem `scratch`/`distroless` com *cold start* quase instantâneo |

### 8.2 Vale a Pena Fazer o Dashboard em Rust? (Análise de Trade-offs)

Depende de **onde** o Rust entra no projeto:

- **Rust no Back-end e Workers (`Axum` + `Tokio`) — Altamente recomendado:** É exatamente onde Rust brilha neste domínio. *Health checks* simultâneos, validação estrita de SSRF em nível de socket/DNS, assinatura HMAC-SHA256, *rate limiting* em memória e workers de fila `SKIP LOCKED` ficam mais rápidos, seguros e baratos de manter no ar 24/7 do que em Node.js ou Python.
- **Rust no Front-end Web via WebAssembly (`Leptos` / `Dioxus`) — Não recomendado para este objetivo:** Como o dashboard precisa ficar aberto na web para validação rápida por recrutadores e *tech leads*, WASM traz desvantagens práticas: bundle inicial mais pesado, menos bibliotecas prontas para gráficos de séries temporais e tabelas complexas, além de reduzir a aderência direta a vagas de front-end/full-stack que exigem React e TypeScript.
- **Rust como App Desktop de Validação (`Tauri v2` + React/TS) — Opcional na v3:** Se você quiser um painel desktop leve que fique aberto na bandeja do sistema (*system tray*) exibindo alertas nativos do SO, o **Tauri v2** reaproveita 100% do mesmo front-end React/TS da versão web com backend local em Rust. Porém, a **versão web pública continua obrigatória** para que qualquer pessoa valide o projeto em 1 clique sem baixar executável.
- **Plano B de velocidade (caso queira entregar em metade do tempo):** Se a prioridade absoluta for colocar a v1 e a v2 no ar em 2 semanas com menor curva de aprendizado, troque apenas o backend Rust por **Node.js + TypeScript (Fastify + Zod + Prisma/Drizzle)**, compartilhando tipos entre front e back.

### 8.3 Crates Principais do Backend em Rust

| Responsabilidade | Crate | Papel na Arquitetura |
| :--- | :--- | :--- |
| Servidor HTTP e roteamento | `axum` + `tower-http` | API REST, CORS, compressão, tracing e middlewares de auth/RBAC |
| Runtime assíncrono | `tokio` | Execução concorrente da API, scheduler de checks e pool de webhook workers |
| Acesso ao PostgreSQL | `sqlx` (async, compile-time checked) | Queries verificadas em tempo de compilação e `FOR UPDATE SKIP LOCKED` |
| Cliente HTTP (Checks & Webhooks) | `reqwest` (com `rustls`) | Timeouts rígidos, leitura limitada a 64 KB e controle de redirects |
| Criptografia e Autenticação | `hmac`, `sha2`, `jsonwebtoken`, `aes-gcm` | Assinatura HMAC-SHA256 de webhooks, validação de JWT e segredos em repouso |
| Observabilidade Interna | `tracing` + `tracing-subscriber` | Logs estruturados em JSON com `request_id` e `delivery_id` |

### 8.4 Roadmap Faseado (Sem Travar no Escopo)

#### Fase 1 — MVP Apresentável (Semanas 1 e 2)
- Setup do monorepo (`apps/web` em React/Vite/TS e `apps/api` em Rust/Axum) + migrations SQL no Supabase.
- Autenticação via JWT (JWKS), criação de organização e middleware RBAC (`Owner`, `Admin`, `Developer`, `Viewer`).
- CRUD de monitores com validação SSRF e worker concorrente de *health checks* em `Tokio`.
- Regra de anti-flapping, abertura/fechamento automático de incidentes e cálculo de uptime/latência.
- **Status Page pública** funcional (`/status/:slug`) monitorando seus próprios projetos no ar.

#### Fase 2 — O Diferencial Sênior (Semanas 3 e 4)
- Motor completo de Webhooks em Rust: fila transacional (`SKIP LOCKED`), assinatura HMAC-SHA256 com rotação dual-secret, *exponential backoff + jitter*, DLQ e *circuit breaker*.
- **Inspetor visual de entregas** no dashboard + Replay individual e em lote com `Idempotency-Key`.
- **Chaos Receiver** embutido (`/api/demo/receiver/:mode`) para demonstração interativa no portfólio.
- Trilha de auditoria (`audit_logs`) e chaves de API programáticas (`ph_live_...`).

### 8.5 Pirâmide de Testes Obrigatórios
Para que o repositório impressione na revisão de código, priorize testes nos pontos críticos de engenharia:

1. **Testes Unitários (`cargo test`):**
   - Validador SSRF (IPv4 privado, IPv6 loopback, `localhost`, CIDRs limítrofes).
   - Assinatura e verificação HMAC-SHA256 (incluindo janela de tolerância de timestamp e dual-secret).
   - Máquina de estados anti-flapping (`UP -> FAIL -> UP` não abre incidente; `UP -> FAIL -> FAIL` abre).
   - Cálculo de *backoff* exponencial e *jitter* dentro dos limites esperados.
2. **Testes de Integração (PostgreSQL real via Docker):**
   - Matriz RBAC completa garantindo `403 Forbidden` para cada ação não autorizada.
   - Isolamento multi-tenant garantindo que `Org A` recebe `404` ao tentar ler recursos da `Org B`.
   - Concorrência no worker de webhooks: duas tasks `Tokio` simultâneas fazendo claim com `FOR UPDATE SKIP LOCKED` nunca processam a mesma entrega ao mesmo tempo.
3. **Teste End-to-End (Smoke Test do Portfólio):**
   - Fluxo completo usando o *Chaos Receiver* em modo `/flaky`: monitor falha 2x -> incidente abre -> webhook falha 2x com backoff -> 3ª tentativa entrega `200 OK` -> auditoria registra toda a cadeia.
