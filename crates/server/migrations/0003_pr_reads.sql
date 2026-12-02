-- G3: which PRs changed since the user last opened them. One JSON `ReadStore` per account.
CREATE TABLE pr_reads (
  account TEXT PRIMARY KEY,
  state TEXT NOT NULL
);
