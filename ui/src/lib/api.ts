import { createClient } from '@connectrpc/connect';
import { createConnectTransport } from '@connectrpc/connect-web';
import { AiReviewService } from '../client/anvil/v1/ai_review_pb.ts';
import { AgentService } from '../client/anvil/v1/agent_pb.ts';
import { AuthService } from '../client/anvil/v1/auth_pb.ts';
import { GoalService } from '../client/anvil/v1/goal_pb.ts';
import { GuideService } from '../client/anvil/v1/guide_pb.ts';
import { InboxService } from '../client/anvil/v1/inbox_pb.ts';
import { IssueService } from '../client/anvil/v1/issue_pb.ts';
import { ItsaplanService } from '../client/anvil/v1/itsaplan_pb.ts';
import { HealthService } from '../client/anvil/v1/health_pb.ts';
import { LocalService } from '../client/anvil/v1/local_pb.ts';
import { PrService } from '../client/anvil/v1/pr_pb.ts';
import { QueueService } from '../client/anvil/v1/queue_pb.ts';
import { SettingsService } from '../client/anvil/v1/settings_pb.ts';
import { TerminalService } from '../client/anvil/v1/terminal_pb.ts';
import { WorkService } from '../client/anvil/v1/work_pb.ts';
import { WorkbenchService } from '../client/anvil/v1/workbench_pb.ts';
import { inTauri, ipcFetch } from './ipc.ts';

// In the Tauri app over IPC, in a browser tab over HTTP: nobody chooses (goals/tauri, fact 2).
const transport = createConnectTransport({ baseUrl: '/api', fetch: inTauri() ? ipcFetch : undefined });

export const health = createClient(HealthService, transport);
export const settings = createClient(SettingsService, transport);
export const auth = createClient(AuthService, transport);
export const queue = createClient(QueueService, transport);
export const pr = createClient(PrService, transport);
export const agent = createClient(AgentService, transport);
export const guide = createClient(GuideService, transport);
export const local = createClient(LocalService, transport);
export const aiReview = createClient(AiReviewService, transport);
export const terminal = createClient(TerminalService, transport);
export const issue = createClient(IssueService, transport);
export const inbox = createClient(InboxService, transport);
export const goal = createClient(GoalService, transport);
export const itsaplan = createClient(ItsaplanService, transport);
export const workbench = createClient(WorkbenchService, transport);
export const work = createClient(WorkService, transport);
