// The inbox as the server last sent it, on the terminals stream (one stream fewer for the page): every thread, and
// how many wait for the reader (the sidebar's badge), and the manual steps group sessions stopped on.
import type { InboxStep, InboxThread } from '../client/anvil/v1/inbox_pb.ts';

export const inboxList = $state({ threads: [] as InboxThread[], waiting: 0, steps: [] as InboxStep[] });
