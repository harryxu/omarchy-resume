# GitHub issue tracker

Issues and specs live in GitHub Issues. Set `GH_REPO=harryxu/omarchy-resume` in the environment for the commands below so they target this repository from any checkout.

## Issue operations

- Publish a spec or ticket with `gh issue create --title "<title>" --body-file <file>`.
- Fetch a ticket with `gh issue view <number> --json number,title,body,labels,comments`.
- List tickets with `gh issue list --state open --json number,title,body,labels,comments`. Use `--label` to filter by triage role and set `--limit` for larger queues.
- Comment with `gh issue comment <number> --body "<comment>"`. Use `--body-file` for multiline comments.
- Change triage labels with `gh issue edit <number> --add-label "<label>"` or `--remove-label "<label>"`. Read [the triage label mapping](triage-labels.md) for the label strings.
- Close a ticket by posting the disposition as a comment, then running `gh issue close <number>`. If the issue is already closed, post the comment on its own.

## Parent issues and blockers

- Create a sub-issue with `gh issue create --parent <parent> --title "<title>" --body-file <file>`. Link an existing child with `gh issue edit <parent> --add-sub-issue <child>`. If sub-issues are unavailable, add the child to a task list in the parent and put `Part of #<parent>` at the top of the child.
- Record dependencies with `gh issue create --blocked-by <blocker>,<blocker> --title "<title>" --body-file <file>` or `gh issue edit <child> --add-blocked-by <blocker>`. If native dependencies are unavailable, record them as `Blocked by: #<number>, #<number>` near the top of the child. The child is unblocked once every blocker is closed.
- List open native blockers with `gh api --paginate 'repos/{owner}/{repo}/issues/<number>/dependencies/blocked_by' --jq '.[] | select(.state == "open") | .number'`. For dependencies recorded in the body, check each referenced issue's state with `gh issue view <number> --json state`.

## Pull requests as a triage surface

**PRs as a request surface: no.**

When enabled, apply the same triage labels and states to external PRs. List them with `gh api --paginate 'repos/{owner}/{repo}/pulls?state=open' --jq '.[] | select(.author_association | IN("OWNER","MEMBER","COLLABORATOR") | not) | {number, title, author: .user.login, labels: [.labels[].name]}'`. Read the PR with `gh pr view <number>`, fetch its comments with `gh pr view <number> --comments`, and inspect changes with `gh pr diff <number>`. Use `gh pr comment`, `gh pr edit`, and `gh pr close` to update it. For a bare number, try `gh pr view <number>` first, then `gh issue view <number>`.

## Wayfinding

- Create the map as a GitHub issue with the `wayfinder:map` label and keep its Notes, Decisions-so-far, and Fog sections in the issue body.
- Use a sub-issue per ticket and label each with its `wayfinder:<type>` label. Use the parent task list when sub-issues are unavailable.
- List the map's sub-issues with `gh api --paginate 'repos/{owner}/{repo}/issues/<map>/sub_issues'` or read the map's task list. Select the first open, unassigned ticket in map order with every blocker closed.
- Claim the ticket with `gh issue edit <number> --add-assignee @me` before starting work.
- Post the answer on the ticket, close it, and add a brief decision with a link to the answer under Decisions-so-far in the map.
