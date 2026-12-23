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
42 services, 388 Operations.

| Service | Id | Login | Operations | Triggers | Checked against |
|---|---|---|---|---|---|
| Airtable | `airtable` | token | `record.list`, `record.get`, `record.create`, `record.update`, `record.upsert`, `record.delete`, `attachment.add`, `base.list`, `base.schema` | - | specification, 2026-12-23 |
| Asana | `asana` | token | `task.create`, `task.get`, `task.update`, `task.delete`, `task.comment`, `task.subtask`, `project.tasks`, `project.sections`, `section.add_task`, `project.list`, `workspace.list` | - | specification, 2026-12-23 |
| Bitbucket | `bitbucket` | user and password, token | `repository.list`, `repository.get`, `pull_request.create`, `pull_request.get`, `pull_request.list`, `pull_request.merge`, `comment.create`, `comment.list`, `pipeline.run`, `pipeline.get` | - | specification, 2026-12-23 |
| Brevo | `brevo` | key | `email.send`, `email.events`, `contact.create`, `contact.get`, `contact.update`, `contact.delete`, `contact.list`, `list.list`, `list.add`, `list.remove`, `sms.send` | - | specification, 2026-12-23 |
| Calendly | `calendly` | token | `user.me`, `event.list`, `event.get`, `event.invitees`, `event.cancel`, `event_type.list`, `link.create` | - | specification, 2026-12-23 |
| CircleCI | `circleci` | key | `pipeline.run`, `pipeline.get`, `pipeline.list`, `pipeline.workflows`, `workflow.get`, `workflow.jobs`, `workflow.cancel`, `workflow.rerun` | - | specification, 2026-12-23 |
| ClickUp | `clickup` | key | `task.create`, `task.get`, `task.update`, `task.delete`, `task.list`, `comment.create`, `comment.list`, `workspace.list`, `space.list`, `folder.list`, `list.in_folder`, `list.in_space` | - | specification, 2026-12-23 |
| Cloudflare | `cloudflare` | token | `zone.list`, `record.list`, `record.create`, `record.update`, `record.delete`, `cache.purge`, `kv.get`, `kv.put`, `kv.delete` | - | specification, 2026-12-23 |
| Confluence | `confluence` | user and password | `page.create`, `page.get`, `page.update`, `page.delete`, `page.list`, `space.list`, `space.pages`, `comment.create`, `comment.list` | - | specification, 2026-12-23 |
| DigitalOcean | `digitalocean` | token | `droplet.list`, `droplet.get`, `droplet.create`, `droplet.delete`, `droplet.action`, `record.list`, `record.create`, `record.delete`, `app.list`, `app.deploy` | - | specification, 2026-12-23 |
| Discord | `discord` | key | `message.send`, `file.send`, `message.get`, `message.list`, `message.update`, `message.delete`, `reaction.add`, `channel.get`, `channel.list`, `channel.create`, `direct.open`, `member.list`, `role.add`, `role.remove` | - | specification, 2026-12-23 |
| Figma | `figma` | key | `file.get`, `file.nodes`, `image.render`, `version.list`, `comment.list`, `comment.create`, `user.me` | - | specification, 2026-12-23 |
| Gitea | `gitea` | key | `issue.create`, `issue.get`, `issue.update`, `issue.list`, `comment.create`, `comment.list`, `pull.create`, `pull.list`, `repo.get`, `repo.list`, `file.get`, `file.put`, `release.create`, `release.list` | `repository.event` | specification, 2026-12-23 |
| GitLab | `gitlab` | key, OAuth2 | `issue.create`, `issue.get`, `issue.update`, `issue.list`, `note.create`, `note.list`, `merge_request.create`, `merge_request.get`, `merge_request.list`, `merge_request.merge`, `project.get`, `project.list`, `pipeline.run`, `pipeline.get`, `pipeline.list`, `file.get`, `file.create`, `file.update`, `release.create` | `project.event` | specification, 2026-12-23 |
| Gmail | `gmail` | OAuth2 | `message.send`, `message.list`, `message.get`, `message.labels`, `message.trash`, `thread.get`, `label.list`, `label.create` | - | specification, 2026-12-23 |
| Google Calendar | `google-calendar` | OAuth2 | `event.create`, `event.get`, `event.update`, `event.delete`, `event.list`, `event.quick_add`, `calendar.list`, `free_busy.query` | `event.changed` | specification, 2026-12-23 |
| Google Drive | `google-drive` | OAuth2 | `file.list`, `file.get`, `file.download`, `file.export`, `file.create`, `file.upload`, `file.update`, `file.copy`, `file.delete`, `file.share` | - | specification, 2026-12-23 |
| Google Tasks | `google-tasks` | OAuth2 | `task.create`, `task.get`, `task.update`, `task.delete`, `task.list`, `list.list`, `list.create` | - | specification, 2026-12-23 |
| Gotify | `gotify` | key | `message.send`, `message.list`, `message.delete`, `application.list` | - | specification, 2026-12-23 |
| HubSpot | `hubspot` | token | `contact.create`, `contact.get`, `contact.update`, `contact.search`, `company.create`, `company.get`, `company.update`, `company.search`, `deal.create`, `deal.get`, `deal.update`, `deal.search`, `ticket.create`, `ticket.get`, `ticket.update`, `ticket.search`, `contact.delete`, `note.create`, `association.create` | - | specification, 2026-12-23 |
| Intercom | `intercom` | token | `contact.create`, `contact.get`, `contact.update`, `contact.search`, `contact.note`, `contact.tag`, `conversation.get`, `conversation.search`, `conversation.reply`, `conversation.close`, `ticket.create`, `tag.list`, `admin.list` | - | specification, 2026-12-23 |
| Jira | `jira` | user and password | `issue.create`, `issue.get`, `issue.update`, `issue.delete`, `issue.search`, `issue.assign`, `transition.list`, `issue.transition`, `comment.create`, `comment.list`, `attachment.add`, `project.list`, `user.search` | - | specification, 2026-12-23 |
| Klaviyo | `klaviyo` | key | `profile.create`, `profile.get`, `profile.update`, `profile.list`, `event.create`, `event.list`, `list.list`, `list.add` | - | specification, 2026-12-23 |
| LINE | `line` | token | `message.push`, `message.reply`, `message.multicast`, `message.broadcast`, `profile.get`, `quota.get` | - | specification, 2026-12-23 |
| Mailchimp | `mailchimp` | token | `member.add`, `member.put`, `member.get`, `member.archive`, `member.list`, `member.tags`, `audience.list`, `campaign.create`, `campaign.content`, `campaign.send`, `campaign.list` | - | specification, 2026-12-23 |
| Mattermost | `mattermost` | token | `post.create`, `post.get`, `post.update`, `post.delete`, `reaction.add`, `file.upload`, `channel.create`, `channel.direct`, `channel.by_name`, `channel.list`, `user.by_name`, `user.by_email` | - | specification, 2026-12-23 |
| Microsoft Teams | `microsoft-teams` | OAuth2 | `message.send`, `message.reply`, `message.list`, `chat.send`, `chat.messages`, `chat.list`, `team.list`, `channel.list` | - | specification, 2026-12-23 |
| Microsoft To Do | `microsoft-todo` | OAuth2 | `task.create`, `task.update`, `task.get`, `task.list`, `task.delete`, `list.list`, `list.create` | - | specification, 2026-12-23 |
| Netlify | `netlify` | token | `site.list`, `site.get`, `deploy.list`, `deploy.get`, `form.list`, `submission.list` | - | specification, 2026-12-23 |
| ntfy | `ntfy` | token | `message.send` | - | documentation |
| OneDrive | `onedrive` | OAuth2 | `drive.get`, `file.list`, `file.get`, `file.download`, `file.update`, `folder.create`, `file.delete` | - | specification, 2026-12-23 |
| Outlook | `outlook` | OAuth2 | `mail.send`, `mail.list`, `mail.get`, `mail.update`, `mail.delete`, `event.create`, `event.list`, `event.get`, `event.delete` | - | specification, 2026-12-23 |
| Pipedrive | `pipedrive` | key | `deal.create`, `deal.get`, `deal.update`, `deal.list`, `deal.search`, `person.create`, `person.get`, `person.update`, `person.search`, `organization.create`, `organization.search`, `activity.create`, `note.create` | - | specification, 2026-12-23 |
| Postmark | `postmark` | key | `email.send`, `email.template`, `message.list`, `bounce.list`, `stats.get` | - | specification, 2026-12-23 |
| Resend | `resend` | token | `email.send`, `email.get`, `email.list`, `contact.create`, `contact.list`, `domain.list` | - | specification, 2026-12-23 |
| SendGrid | `sendgrid` | token | `mail.send`, `mail.template` | - | specification, 2026-12-23 |
| Sentry | `sentry` | token | `issue.list`, `issue.get`, `issue.update`, `issue.events`, `event.list`, `project.list`, `release.create`, `release.list`, `deploy.create` | - | specification, 2026-12-23 |
| Todoist | `todoist` | token | `task.create`, `task.quick_add`, `task.get`, `task.update`, `task.close`, `task.reopen`, `task.delete`, `task.list`, `task.filter`, `project.list`, `project.create`, `comment.create` | - | specification, 2026-12-23 |
| Trello | `trello` | key | `card.create`, `card.get`, `card.update`, `card.delete`, `card.comment`, `card.attach`, `board.list`, `board.lists`, `board.cards`, `list.create`, `list.cards`, `search.query` | - | specification, 2026-12-23 |
| Twilio | `twilio` | user and password | `message.send`, `message.get`, `message.list`, `call.create`, `call.get`, `call.end`, `call.list`, `number.list` | - | specification, 2026-12-23 |
| Typeform | `typeform` | token | `form.list`, `form.get`, `response.list`, `response.delete`, `form.delete` | `response.new` | specification, 2026-12-23 |
| Zendesk | `zendesk` | user and password, token | `ticket.create`, `ticket.get`, `ticket.update`, `ticket.comment`, `ticket.list`, `ticket.comments`, `search.query`, `user.put`, `user.search` | - | specification, 2026-12-23 |
<!-- end -->
<!-- vale on -->
