import { render, screen } from '@testing-library/react';
import { expect, test } from 'vitest';
import App from './App';

test('renders_app_name', () => {
  render(<App />);
  expect(screen.getByText('RelayPulse')).toBeInTheDocument();
});
