import { createClient } from '@connectrpc/connect';
import { createConnectTransport } from '@connectrpc/connect-web';
import { AccessService } from '../client/anvil/v1/access_pb.ts';
import { AiReviewService } from '../client/anvil/v1/ai_review_pb.ts';
import { AgentService } from '../client/anvil/v1/agent_pb.ts';
import { AuthService } from '../client/anvil/v1/auth_pb.ts';
import { FilesService } from '../client/anvil/v1/files_pb.ts';
import { GoalService } from '../client/anvil/v1/goal_pb.ts';
import { GuideService } from '../client/anvil/v1/guide_pb.ts';
import { InboxService } from '../client/anvil/v1/inbox_pb.ts';
import { IssueService } from '../client/anvil/v1/issue_pb.ts';
import { HealthService } from '../client/anvil/v1/health_pb.ts';
import { LocalService } from '../client/anvil/v1/local_pb.ts';
import { OverviewService } from '../client/anvil/v1/overview_pb.ts';
import { PairService } from '../client/anvil/v1/pair_pb.ts';
import { PrService } from '../client/anvil/v1/pr_pb.ts';
import { PushService } from '../client/anvil/v1/push_pb.ts';
import { QueueService } from '../client/anvil/v1/queue_pb.ts';
import { SearchService } from '../client/anvil/v1/search_pb.ts';
import { SettingsService } from '../client/anvil/v1/settings_pb.ts';
import { TerminalService } from '../client/anvil/v1/terminal_pb.ts';
import { WorkService } from '../client/anvil/v1/work_pb.ts';
import { WorkbenchService } from '../client/anvil/v1/workbench_pb.ts';
import { inTauri, ipcFetch } from './ipc.ts';
import { toSignIn, watchSignIn } from './signIn.ts';
import { makeStreamFetch, watchAgain } from './streams.ts';

// In the Tauri app over IPC, in a browser tab over HTTP, its streams over WebSockets: nobody chooses (goals/tauri, fact 2).
const transport = createConnectTransport({
	baseUrl: '/api',
	fetch: inTauri() ? ipcFetch : makeStreamFetch(watchSignIn((...args) => fetch(...args), toSignIn)),
	interceptors: [watchAgain]
});

export const access = createClient(AccessService, transport);
export const health = createClient(HealthService, transport);
export const settings = createClient(SettingsService, transport);
export const search = createClient(SearchService, transport);
export const auth = createClient(AuthService, transport);
export const push = createClient(PushService, transport);
export const queue = createClient(QueueService, transport);
export const pr = createClient(PrService, transport);
export const agent = createClient(AgentService, transport);
export const guide = createClient(GuideService, transport);
export const local = createClient(LocalService, transport);
export const aiReview = createClient(AiReviewService, transport);
export const terminal = createClient(TerminalService, transport);
export const issue = createClient(IssueService, transport);
export const inbox = createClient(InboxService, transport);
export const files = createClient(FilesService, transport);
export const goal = createClient(GoalService, transport);
export const workbench = createClient(WorkbenchService, transport);
export const work = createClient(WorkService, transport);
export const overview = createClient(OverviewService, transport);
export const pair = createClient(PairService, transport);
