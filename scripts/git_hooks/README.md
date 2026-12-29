# Local Git hooks

Run `bash scripts/git_hooks.sh install` once per checkout. Installation
preserves custom hook paths. The commit message hook accepts one nonempty
line of at most 50 characters.

The pre-commit hook checks the staged diff for whitespace errors and parses
the shell scripts and executable hooks from the exact Git tree. It takes
the publication lock and confirms that the index and HEAD are unchanged
before recording the tree in `refs/terlan/precommit-source-v1`. No compiler,
package manager, build cache or network connection is needed.

Pushes to `main` and version tags require the same tree. To recheck a
candidate locally, stage its contents and run `bash scripts/git_hooks.sh check`.
This receipt covers source hygiene only. Compiler tests, proof checks and
release evidence have their own commands and results.

Run `bash scripts/git_hooks_test.sh` and `bash scripts/git_commit_message_test.sh`
to exercise the hooks in disposable repositories.
