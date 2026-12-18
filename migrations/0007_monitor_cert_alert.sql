ALTER TABLE monitors
    ADD COLUMN last_cert_alert_days integer CHECK (last_cert_alert_days IN (7, 14));
