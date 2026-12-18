// Lock files: written by package managers, not read in review. A diff shows them quiet (one bar) until asked.
const LOCK = /(\.lock|\.lockb|-lock\.json|-lock\.yaml|\.lockfile|^go\.sum|^packages\.lock\.json)$/;

export const isLockFile = (path: string) => LOCK.test(path.split('/').pop() ?? path);
