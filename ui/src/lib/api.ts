import { createClient } from '@connectrpc/connect';
import { createConnectTransport } from '@connectrpc/connect-web';
import { HealthService } from '../client/anvil/v1/health_pb.ts';
import { SettingsService } from '../client/anvil/v1/settings_pb.ts';

const transport = createConnectTransport({ baseUrl: '/api' });

export const health = createClient(HealthService, transport);
export const settings = createClient(SettingsService, transport);
