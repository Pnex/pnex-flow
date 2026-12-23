# Connector catalog

| Topic | Doc |
|---|---|
| Installation, format, how to add a service | `connectors.md` §3.4, §3.9 |

## 1. Summary

This doc gives the services of the Catalog. `connectors.md` gives the five Connectors of the binary: GitHub, Google Sheets, Notion, Slack and Telegram.

An Operation is not the full API of a service. "Checked against" says how we know that the requests are correct:

- **specification**: `connector_gen.py` compared each path, each parameter and each type with the official specification of this date.
- **documentation**: the author read the official pages that the Manifest names in `source`.

**Caution:** No Operation of this table ran against the real service. The tests use a mock server.

## 2. Services

<!-- vale off -->
<!-- generated: connector_gen.py table -->
12 services, 128 Operations.

| Service | Id | Login | Operations | Triggers | Checked against |
|---|---|---|---|---|---|
| Bitbucket | `bitbucket` | user and password, token | `repository.list`, `repository.get`, `pull_request.create`, `pull_request.get`, `pull_request.list`, `pull_request.merge`, `comment.create`, `comment.list`, `pipeline.run`, `pipeline.get` | - | specification, 2026-12-23 |
| CircleCI | `circleci` | key | `pipeline.run`, `pipeline.get`, `pipeline.list`, `pipeline.workflows`, `workflow.get`, `workflow.jobs`, `workflow.cancel`, `workflow.rerun` | - | specification, 2026-12-23 |
| Cloudflare | `cloudflare` | token | `zone.list`, `record.list`, `record.create`, `record.update`, `record.delete`, `cache.purge`, `kv.get`, `kv.put`, `kv.delete` | - | specification, 2026-12-23 |
| Confluence | `confluence` | user and password | `page.create`, `page.get`, `page.update`, `page.delete`, `page.list`, `space.list`, `space.pages`, `comment.create`, `comment.list` | - | specification, 2026-12-23 |
| DigitalOcean | `digitalocean` | token | `droplet.list`, `droplet.get`, `droplet.create`, `droplet.delete`, `droplet.action`, `record.list`, `record.create`, `record.delete`, `app.list`, `app.deploy` | - | specification, 2026-12-23 |
| Discord | `discord` | key | `message.send`, `file.send`, `message.get`, `message.list`, `message.update`, `message.delete`, `reaction.add`, `channel.get`, `channel.list`, `channel.create`, `direct.open`, `member.list`, `role.add`, `role.remove` | - | specification, 2026-12-23 |
| Figma | `figma` | key | `file.get`, `file.nodes`, `image.render`, `version.list`, `comment.list`, `comment.create`, `user.me` | - | specification, 2026-12-23 |
| Gitea | `gitea` | key | `issue.create`, `issue.get`, `issue.update`, `issue.list`, `comment.create`, `comment.list`, `pull.create`, `pull.list`, `repo.get`, `repo.list`, `file.get`, `file.put`, `release.create`, `release.list` | `repository.event` | specification, 2026-12-23 |
| GitLab | `gitlab` | key, OAuth2 | `issue.create`, `issue.get`, `issue.update`, `issue.list`, `note.create`, `note.list`, `merge_request.create`, `merge_request.get`, `merge_request.list`, `merge_request.merge`, `project.get`, `project.list`, `pipeline.run`, `pipeline.get`, `pipeline.list`, `file.get`, `file.create`, `file.update`, `release.create` | `project.event` | specification, 2026-12-23 |
| Jira | `jira` | user and password | `issue.create`, `issue.get`, `issue.update`, `issue.delete`, `issue.search`, `issue.assign`, `transition.list`, `issue.transition`, `comment.create`, `comment.list`, `attachment.add`, `project.list`, `user.search` | - | specification, 2026-12-23 |
| Netlify | `netlify` | token | `site.list`, `site.get`, `deploy.list`, `deploy.get`, `form.list`, `submission.list` | - | specification, 2026-12-23 |
| Sentry | `sentry` | token | `issue.list`, `issue.get`, `issue.update`, `issue.events`, `event.list`, `project.list`, `release.create`, `release.list`, `deploy.create` | - | specification, 2026-12-23 |
<!-- end -->
<!-- vale on -->
