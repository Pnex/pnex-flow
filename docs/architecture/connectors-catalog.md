# Connector catalog

| Topic | Doc |
|---|---|
| Installation, format, how to add a service | `connectors.md` §3.4, §3.9 |

## 1. Summary

This doc gives the services of the Catalog. `connectors.md` gives the five Connectors of the binary: GitHub, Google Sheets, Notion, Slack and Telegram.

An Operation is not the full API of a service. "Checked against" says how we know that the requests are correct:

- **specification**: `connector_gen.py` compared each path, each parameter and each type with the official specification of this date.
- **documentation**: the author read the official pages that the Manifest names in `source`.

**Caution:** No Operation of this table ran against the real service. The tests use a mock server. Only the S3 Operations ran against a real server, MinIO.

## 2. Services

<!-- vale off -->
<!-- generated: connector_gen.py table -->
222 services, 2472 Operations.

| Service | Id | Login | Operations | Triggers | Checked against |
|---|---|---|---|---|---|
| AbuseIPDB | `abuseipdb` | key | `address.check`, `address.reports`, `address.report`, `address.clear`, `network.check`, `blacklist.get` | - | documentation |
| ActiveCampaign | `activecampaign` | key | `contact.create`, `contact.sync`, `contact.get`, `contact.update`, `contact.delete`, `contact.list`, `contact.subscribe`, `contact.tag`, `contact.untag`, `contact.note`, `list.list`, `tag.create`, `tag.list`, `deal.create`, `deal.update`, `deal.get`, `deal.list` | - | specification, 2026-12-23 |
| AdGuard Home | `adguard-home` | user and password | `server.status`, `protection.set`, `statistics.get`, `log.list`, `filter.list`, `filter.add`, `filter.remove`, `filter.refresh`, `filter.check`, `rewrite.list`, `rewrite.add`, `rewrite.delete`, `client.list` | - | specification, 2026-12-23 |
| Adyen | `adyen` | key | `link.create`, `link.get`, `link.expire`, `payment.capture`, `payment.refund`, `payment.cancel`, `payment.reverse`, `method.list` | - | specification, 2026-12-23 |
| Airtable | `airtable` | token | `record.list`, `record.get`, `record.create`, `record.update`, `record.upsert`, `record.delete`, `attachment.add`, `base.list`, `base.schema` | - | specification, 2026-12-23 |
| Algolia | `algolia` | key | `record.search`, `record.browse`, `record.add`, `record.put`, `record.update`, `record.get`, `record.delete`, `index.list` | - | specification, 2026-12-23 |
| Appwrite | `appwrite` | key | `row.list`, `row.get`, `row.create`, `row.update`, `row.delete`, `table.list`, `user.create`, `user.list`, `user.get`, `user.delete`, `function.run`, `email.send`, `file.upload`, `file.list`, `file.download`, `file.delete` | - | specification, 2026-12-23 |
| Asana | `asana` | token | `task.create`, `task.get`, `task.update`, `task.delete`, `task.comment`, `task.subtask`, `project.tasks`, `project.sections`, `section.add_task`, `project.list`, `workspace.list` | - | specification, 2026-12-23 |
| Auth0 | `auth0` | OAuth2 client | `user.create`, `user.get`, `user.find`, `user.update`, `user.delete`, `user.list`, `user.roles`, `user.add_roles`, `user.remove_roles`, `user.verify`, `role.list`, `log.list` | - | specification, 2026-12-23 |
| Amazon DynamoDB | `aws-dynamodb` | AWS access key | `item.put`, `item.get`, `item.update`, `item.delete`, `item.query`, `item.scan`, `item.batch_get`, `item.batch_write`, `item.transact`, `statement.run`, `table.list`, `table.get` | - | documentation |
| Amazon EventBridge | `aws-eventbridge` | AWS access key | `event.send`, `bus.list`, `rule.list`, `rule.get`, `rule.put`, `rule.enable`, `rule.disable`, `rule.delete`, `target.list`, `target.put`, `target.remove` | - | documentation |
| AWS Lambda | `aws-lambda` | AWS access key | `function.invoke`, `function.invoke_async`, `function.list`, `function.get`, `function.update`, `function.publish`, `alias.list`, `concurrency.get`, `concurrency.set`, `concurrency.delete`, `source.list`, `source.update` | - | documentation |
| Amazon S3 | `aws-s3` | AWS access key | `bucket.list`, `object.list`, `folder.list`, `object.get`, `object.put`, `object.copy`, `object.delete`, `object.info` | - | documentation |
| AWS Secrets Manager | `aws-secrets-manager` | AWS access key | `secret.get`, `secret.create`, `secret.put`, `secret.update`, `secret.describe`, `secret.list`, `secret.delete`, `secret.restore`, `secret.rotate`, `password.random` | - | documentation |
| Amazon SES | `aws-ses` | AWS access key | `email.send`, `email.send_template`, `template.list`, `identity.list`, `identity.get`, `list.list`, `contact.create`, `contact.get`, `contact.update`, `contact.delete`, `contact.list`, `suppression.add`, `suppression.remove`, `suppression.list`, `account.get` | - | documentation |
| Amazon SNS | `aws-sns` | AWS access key | `message.publish`, `sms.send`, `topic.create`, `topic.delete`, `topic.list`, `subscription.create`, `subscription.delete`, `subscription.list`, `subscription.listTopic`, `phone.isOptedOut` | - | documentation |
| Amazon SQS | `aws-sqs` | AWS access key | `message.send`, `message.send_batch`, `message.receive`, `message.delete`, `message.visibility`, `queue.get`, `queue.attributes`, `queue.list`, `queue.create`, `queue.purge` | - | documentation |
| AWS Step Functions | `aws-step-functions` | AWS access key | `execution.start`, `execution.get`, `execution.stop`, `execution.redrive`, `execution.list`, `execution.history`, `machine.list`, `machine.get`, `task.success`, `task.failure`, `task.heartbeat` | - | documentation |
| Azure Blob Storage | `azure-blob` | OAuth2 client | `container.list`, `container.create`, `container.delete`, `file.list`, `file.get`, `file.put`, `file.copy`, `file.tier`, `file.delete` | - | documentation |
| BambooHR | `bamboohr` | user and password | `employee.directory`, `employee.get`, `employee.create`, `employee.update`, `employee.changed`, `field.list`, `user.list`, `timeOff.list`, `timeOff.out`, `timeOff.create`, `timeOff.approve`, `timeOff.deny`, `job.list`, `application.list`, `application.get`, `application.comment`, `application.move` | - | specification, 2026-12-23 |
| Baserow | `baserow` | key | `row.list`, `row.get`, `row.create`, `row.update`, `row.delete`, `field.list` | - | specification, 2026-12-23 |
| Better Stack | `better-stack` | token | `monitor.list`, `monitor.get`, `monitor.create`, `monitor.update`, `monitor.delete`, `monitor.availability`, `incident.list`, `incident.get`, `incident.create`, `incident.acknowledge`, `incident.resolve`, `incident.comment`, `heartbeat.list`, `heartbeat.create`, `page.list`, `report.create` | - | specification, 2026-12-23 |
| BigCommerce | `bigcommerce` | key | `product.list`, `product.get`, `product.create`, `product.update`, `product.delete`, `order.list`, `order.get`, `order.update`, `order.products`, `shipment.create`, `customer.list`, `customer.create` | - | specification, 2026-12-23 |
| Bird | `bird` | token | `sms.send`, `sms.get`, `sms.list`, `whatsapp.send`, `whatsapp.get`, `whatsapp.list`, `email.send`, `email.get`, `contact.create`, `contact.update`, `contact.delete`, `contact.list`, `code.send`, `code.check`, `phone.lookup`, `email.lookup` | `sms.received` | specification, 2026-12-23 |
| Bitbucket | `bitbucket` | user and password, token | `repository.list`, `repository.get`, `pull_request.create`, `pull_request.get`, `pull_request.list`, `pull_request.merge`, `comment.create`, `comment.list`, `pipeline.run`, `pipeline.get` | `repository.event` | specification, 2026-12-23 |
| Bitly | `bitly` | token | `link.shorten`, `link.create`, `link.get`, `link.update`, `link.delete`, `link.expand`, `link.clicks`, `link.countries`, `link.list`, `group.list`, `qrcode.create` | - | specification, 2026-12-23 |
| Bluesky | `bluesky` | password | `post.create`, `post.like`, `post.repost`, `record.delete`, `record.list`, `file.upload`, `timeline.get`, `post.list`, `post.search`, `post.thread`, `post.likes`, `profile.get`, `profile.search`, `follower.list`, `following.list`, `notification.list`, `notification.seen`, `handle.resolve` | - | documentation |
| Box | `box` | OAuth2 | `folder.items`, `folder.create`, `folder.delete`, `file.get`, `file.download`, `file.update`, `file.copy`, `file.delete`, `content.search`, `user.me` | - | specification, 2026-12-23 |
| Brevo | `brevo` | key | `email.send`, `email.events`, `contact.create`, `contact.get`, `contact.update`, `contact.delete`, `contact.list`, `list.list`, `list.add`, `list.remove`, `sms.send` | - | specification, 2026-12-23 |
| Buildkite | `buildkite` | token | `build.create`, `build.get`, `build.list`, `build.list_all`, `build.cancel`, `build.rebuild`, `pipeline.list`, `pipeline.get`, `artifact.list`, `annotation.create`, `agent.list` | - | documentation |
| Cal.com | `cal-com` | token | `booking.create`, `booking.get`, `booking.list`, `booking.reschedule`, `booking.cancel`, `booking.confirm`, `booking.decline`, `slot.list`, `event_type.list`, `event_type.get`, `schedule.list`, `user.me` | `booking.created` | specification, 2026-12-23 |
| Calendly | `calendly` | token | `user.me`, `event.list`, `event.get`, `event.invitees`, `event.cancel`, `event_type.list`, `link.create` | - | specification, 2026-12-23 |
| Chargebee | `chargebee` | user and password | `customer.create`, `customer.get`, `customer.update`, `customer.list`, `subscription.create`, `subscription.get`, `subscription.cancel`, `subscription.list`, `invoice.get`, `invoice.list`, `invoice.pdf`, `invoice.void`, `checkout.create`, `price.list` | - | specification, 2026-12-23 |
| CircleCI | `circleci` | key | `pipeline.run`, `pipeline.get`, `pipeline.list`, `pipeline.workflows`, `workflow.get`, `workflow.jobs`, `workflow.cancel`, `workflow.rerun` | - | specification, 2026-12-23 |
| ClickUp | `clickup` | key | `task.create`, `task.get`, `task.update`, `task.delete`, `task.list`, `comment.create`, `comment.list`, `workspace.list`, `space.list`, `folder.list`, `list.in_folder`, `list.in_space` | - | specification, 2026-12-23 |
| Clockify | `clockify` | key | `entry.create`, `entry.get`, `entry.update`, `entry.delete`, `entry.list`, `timer.stop`, `project.list`, `project.create`, `task.create`, `task.list`, `client.list`, `client.create`, `tag.list`, `user.me`, `workspace.list` | - | specification, 2026-12-23 |
| Close | `close` | user and password | `lead.create`, `lead.get`, `lead.update`, `lead.delete`, `lead.list`, `contact.create`, `contact.get`, `contact.update`, `contact.list`, `opportunity.create`, `opportunity.update`, `opportunity.list`, `task.create`, `task.update`, `task.list`, `note.create`, `status.leads`, `status.opportunities` | - | specification, 2026-12-23 |
| Cloudflare | `cloudflare` | token | `zone.list`, `record.list`, `record.create`, `record.update`, `record.delete`, `cache.purge`, `kv.get`, `kv.put`, `kv.delete` | - | specification, 2026-12-23 |
| Coda | `coda` | token | `row.list`, `row.get`, `row.upsert`, `row.update`, `row.delete`, `table.list`, `column.list`, `doc.list`, `doc.create`, `page.create`, `change.get` | - | specification, 2026-12-23 |
| Confluence | `confluence` | user and password | `page.create`, `page.get`, `page.update`, `page.delete`, `page.list`, `space.list`, `space.pages`, `comment.create`, `comment.list` | - | specification, 2026-12-23 |
| Contentful | `contentful` | token | `entry.create`, `entry.get`, `entry.update`, `entry.publish`, `entry.unpublish`, `entry.archive`, `entry.delete`, `entry.list`, `asset.get`, `asset.list`, `asset.publish`, `contentType.list`, `locale.list` | - | documentation |
| Copper | `copper` | key | `person.create`, `person.get`, `person.find`, `person.update`, `person.delete`, `person.list`, `lead.create`, `lead.get`, `lead.convert`, `lead.list`, `company.create`, `company.list`, `opportunity.create`, `opportunity.update`, `opportunity.list`, `task.create`, `activity.create` | - | documentation |
| Crisp | `crisp` | user and password | `conversation.create`, `conversation.get`, `conversation.list`, `conversation.state`, `conversation.update`, `conversation.assign`, `message.send`, `message.note`, `message.list`, `person.create`, `person.get`, `person.update`, `person.delete`, `person.list`, `person.data`, `person.event` | - | documentation |
| Customer.io | `customer-io` | token | `email.send`, `sms.send`, `push.send`, `broadcast.trigger`, `person.find`, `person.search`, `person.get`, `person.segments`, `person.messages`, `segment.list`, `segment.people`, `segment.count`, `campaign.list` | - | specification, 2026-12-23 |
| Customer.io Track | `customer-io-track` | user and password | `person.put`, `person.delete`, `person.suppress`, `person.unsuppress`, `person.merge`, `event.track`, `event.anonymous`, `device.put`, `segment.add`, `segment.remove` | - | specification, 2026-12-23 |
| Datadog | `datadog` | key | `event.create`, `event.list`, `monitor.list`, `monitor.get`, `monitor.create`, `monitor.delete`, `metric.query`, `host.list`, `host.mute`, `host.unmute` | - | specification, 2026-12-23 |
| DeepL | `deepl` | key | `text.translate`, `text.improve`, `glossary.list`, `usage.get` | - | specification, 2026-12-23 |
| DigitalOcean | `digitalocean` | token | `droplet.list`, `droplet.get`, `droplet.create`, `droplet.delete`, `droplet.action`, `record.list`, `record.create`, `record.delete`, `app.list`, `app.deploy` | - | specification, 2026-12-23 |
| Directus | `directus` | token | `item.list`, `item.get`, `item.create`, `item.update`, `item.delete`, `user.list`, `user.get`, `user.me`, `file.list`, `file.get`, `file.download`, `file.delete` | - | specification, 2026-12-23 |
| Discord | `discord` | key | `message.send`, `file.send`, `message.get`, `message.list`, `message.update`, `message.delete`, `reaction.add`, `channel.get`, `channel.list`, `channel.create`, `direct.open`, `member.list`, `role.add`, `role.remove` | - | specification, 2026-12-23 |
| Discourse | `discourse` | key | `topic.create`, `post.create`, `message.send`, `post.get`, `post.update`, `topic.get`, `topic.update`, `topic.status`, `topic.delete`, `topic.latest`, `content.search`, `category.list`, `user.get`, `user.create`, `invite.create` | `forum.event` | specification, 2026-12-23 |
| Docker Hub | `docker-hub` | password | `repository.list`, `repository.get`, `tag.list`, `tag.get`, `member.list`, `team.list`, `team.create`, `team.members`, `team.addMember`, `team.removeMember`, `token.list` | - | specification, 2026-12-23 |
| Dropbox | `dropbox` | OAuth2 | `folder.list`, `folder.list_next`, `file.upload`, `file.download`, `folder.create`, `file.metadata`, `file.link`, `file.move`, `file.copy`, `file.delete`, `file.search` | - | documentation |
| Elasticsearch | `elasticsearch` | key, user and password | `document.create`, `document.put`, `document.get`, `document.update`, `document.delete`, `document.search`, `document.count`, `document.delete_query`, `index.create`, `index.delete`, `index.list`, `cluster.health` | - | specification, 2026-12-23 |
| Facebook Pages | `facebook-pages` | key | `page.get`, `post.create`, `photo.create`, `post.list`, `post.update`, `post.delete`, `comment.list`, `comment.create` | - | documentation |
| Figma | `figma` | key | `file.get`, `file.nodes`, `image.render`, `version.list`, `comment.list`, `comment.create`, `user.me` | - | specification, 2026-12-23 |
| Fly.io | `fly-io` | token | `app.create`, `app.get`, `app.delete`, `app.list`, `machine.create`, `machine.get`, `machine.list`, `machine.start`, `machine.stop`, `machine.restart`, `machine.wait`, `machine.exec`, `machine.delete`, `volume.list`, `secret.set` | - | specification, 2026-12-23 |
| Freshdesk | `freshdesk` | user and password | `ticket.create`, `ticket.get`, `ticket.update`, `ticket.reply`, `ticket.note`, `ticket.list`, `ticket.search`, `contact.create`, `contact.list` | - | documentation |
| Freshservice | `freshservice` | user and password | `ticket.create`, `ticket.get`, `ticket.update`, `ticket.delete`, `ticket.list`, `ticket.search`, `ticket.reply`, `ticket.note`, `ticket.conversations`, `requester.create`, `requester.get`, `requester.update`, `requester.list`, `agent.list`, `asset.list` | - | documentation |
| Front | `front` | token | `conversation.list`, `conversation.search`, `conversation.get`, `conversation.update`, `conversation.messages`, `conversation.reply`, `conversation.tag`, `comment.create`, `comment.list`, `message.send`, `contact.list`, `contact.get`, `contact.create`, `contact.update`, `tag.list`, `channel.list`, `inbox.list`, `teammate.list` | - | specification, 2026-12-23 |
| Ghost | `ghost` | key | `post.create`, `post.get`, `post.get_slug`, `post.update`, `post.send`, `post.delete`, `post.list`, `page.create`, `page.list`, `member.create`, `member.update`, `member.list`, `image.upload`, `newsletter.list`, `tier.list` | - | documentation |
| Gitea | `gitea` | key | `issue.create`, `issue.get`, `issue.update`, `issue.list`, `comment.create`, `comment.list`, `pull.create`, `pull.list`, `repo.get`, `repo.list`, `file.get`, `file.put`, `release.create`, `release.list` | `repository.event` | specification, 2026-12-23 |
| GitLab | `gitlab` | key, OAuth2 | `issue.create`, `issue.get`, `issue.update`, `issue.list`, `note.create`, `note.list`, `merge_request.create`, `merge_request.get`, `merge_request.list`, `merge_request.merge`, `project.get`, `project.list`, `pipeline.run`, `pipeline.get`, `pipeline.list`, `file.get`, `file.create`, `file.update`, `release.create` | `project.event` | specification, 2026-12-23 |
| Gmail | `gmail` | OAuth2 | `message.send`, `message.list`, `message.get`, `message.labels`, `message.trash`, `thread.get`, `label.list`, `label.create` | - | specification, 2026-12-23 |
| GoCardless | `gocardless` | token | `customer.create`, `customer.get`, `customer.list`, `request.create`, `flow.create`, `mandate.get`, `mandate.cancel`, `mandate.list`, `payment.create`, `payment.get`, `payment.cancel`, `payment.retry`, `payment.list`, `subscription.create`, `subscription.cancel`, `refund.create`, `event.list` | - | specification, 2026-12-23 |
| Google Ads | `google-ads` | OAuth2 | `customer.list`, `report.query`, `campaign.change`, `budget.change`, `adGroup.change`, `ad.change`, `keyword.change`, `conversion.upload` | - | specification, 2026-12-23 |
| Google Analytics | `google-analytics` | OAuth2 | `report.run`, `report.realtime`, `report.pivot`, `metadata.get`, `report.check` | - | specification, 2026-12-23 |
| Google BigQuery | `google-bigquery` | OAuth2 | `query.run`, `query.rows`, `row.insert`, `row.list`, `table.list`, `table.get`, `dataset.list`, `project.list` | - | specification, 2026-12-23 |
| Google Business Profile | `google-business-profile` | OAuth2 | `account.list`, `location.list`, `location.get`, `location.update`, `location.search`, `category.list`, `metric.get`, `keyword.list` | - | specification, 2026-12-23 |
| Google Calendar | `google-calendar` | OAuth2 | `event.create`, `event.get`, `event.update`, `event.delete`, `event.list`, `event.quick_add`, `calendar.list`, `free_busy.query` | `event.changed` | specification, 2026-12-23 |
| Google Chat | `google-chat` | OAuth2 | `message.send`, `message.list`, `message.get`, `message.delete`, `reaction.add`, `space.list`, `space.create`, `member.list` | - | specification, 2026-12-23 |
| Google Cloud Storage | `google-cloud-storage` | OAuth2 | `bucket.list`, `bucket.get`, `object.list`, `object.get`, `object.download`, `object.upload`, `object.copy`, `object.delete` | - | specification, 2026-12-23 |
| Google Contacts | `google-contacts` | OAuth2 | `contact.list`, `contact.search`, `contact.create` | - | specification, 2026-12-23 |
| Google Docs | `google-docs` | OAuth2 | `document.create`, `document.get`, `document.update` | - | specification, 2026-12-23 |
| Google Drive | `google-drive` | OAuth2 | `file.list`, `file.get`, `file.download`, `file.export`, `file.create`, `file.upload`, `file.update`, `file.copy`, `file.delete`, `file.share` | - | specification, 2026-12-23 |
| Google Forms | `google-forms` | OAuth2 | `form.create`, `form.get`, `form.update`, `response.list`, `response.get` | - | specification, 2026-12-23 |
| Google Search Console | `google-search-console` | OAuth2 | `search.query`, `page.inspect`, `site.list`, `site.get`, `site.add`, `site.remove`, `sitemap.list`, `sitemap.submit`, `sitemap.get`, `sitemap.delete` | - | specification, 2026-12-23 |
| Google Slides | `google-slides` | OAuth2 | `presentation.create`, `presentation.get`, `presentation.update`, `page.get`, `page.thumbnail` | - | specification, 2026-12-23 |
| Google Tasks | `google-tasks` | OAuth2 | `task.create`, `task.get`, `task.update`, `task.delete`, `task.list`, `list.list`, `list.create` | - | specification, 2026-12-23 |
| Google Translate | `google-translate` | key | `text.translate`, `text.detect`, `language.list` | - | specification, 2026-12-23 |
| Gotify | `gotify` | key | `message.send`, `message.list`, `message.delete`, `application.list` | - | specification, 2026-12-23 |
| Grafana | `grafana` | token | `annotation.create`, `annotation.list`, `annotation.update`, `annotation.delete`, `dashboard.search`, `dashboard.get`, `dashboard.save`, `dashboard.delete`, `datasource.list`, `folder.list` | - | specification, 2026-12-23 |
| Grist | `grist` | token | `record.list`, `record.create`, `record.update`, `record.upsert`, `record.delete`, `table.list`, `table.create`, `column.list`, `query.run`, `file.upload`, `document.get`, `workspace.list`, `site.list` | - | specification, 2026-12-23 |
| Hacker News | `hacker-news` | - | `item.get`, `user.get`, `story.top`, `story.new`, `story.best`, `story.ask`, `story.show`, `job.list`, `item.search`, `item.searchByDate`, `item.tree` | - | documentation |
| Harvest | `harvest` | key | `time.create`, `time.get`, `time.update`, `time.delete`, `time.restart`, `time.stop`, `time.list`, `project.list`, `project.create`, `client.list`, `client.create`, `task.list`, `invoice.list`, `user.me` | - | documentation |
| HashiCorp Consul | `hashicorp-consul` | key | `key.get`, `key.list`, `key.set`, `key.delete`, `service.list`, `service.nodes`, `service.health`, `check.list`, `node.list` | - | documentation |
| HashiCorp Vault | `hashicorp-vault` | key | `secret.get`, `secret.set`, `secret.list`, `secret.metadata`, `secret.delete`, `version.delete`, `version.restore`, `version.destroy`, `secret.destroy` | - | documentation |
| Have I Been Pwned | `have-i-been-pwned` | key | `account.breaches`, `account.range`, `account.pastes`, `domain.accounts`, `domain.list`, `breach.list`, `breach.get`, `breach.latest`, `subscription.get` | - | documentation |
| Help Scout | `help-scout` | OAuth2 client | `conversation.create`, `conversation.get`, `conversation.list`, `conversation.status`, `conversation.assign`, `conversation.move`, `conversation.tags`, `conversation.delete`, `conversation.reply`, `conversation.note`, `conversation.threads`, `customer.create`, `customer.get`, `customer.list`, `inbox.list`, `user.list` | - | documentation |
| Hetzner Cloud | `hetzner-cloud` | token | `server.list`, `server.get`, `server.create`, `server.update`, `server.delete`, `server.start`, `server.shutdown`, `server.reboot`, `server.image`, `action.get`, `image.list`, `zone.list`, `record.list`, `record.create`, `record.delete` | - | specification, 2026-12-23 |
| Home Assistant | `home-assistant` | token | `action.call`, `action.ask`, `state.get`, `state.list`, `state.set`, `event.fire`, `template.render`, `history.get`, `calendar.events`, `camera.image`, `config.get` | - | documentation |
| HubSpot | `hubspot` | token | `contact.create`, `contact.get`, `contact.update`, `contact.search`, `company.create`, `company.get`, `company.update`, `company.search`, `deal.create`, `deal.get`, `deal.update`, `deal.search`, `ticket.create`, `ticket.get`, `ticket.update`, `ticket.search`, `contact.delete`, `note.create`, `association.create` | - | specification, 2026-12-23 |
| Hunter | `hunter` | key | `domain.search`, `email.find`, `email.verify`, `domain.count`, `company.get`, `lead.list`, `lead.get`, `lead.save`, `lead.delete`, `list.list`, `list.create`, `account.get` | - | documentation |
| Immich | `immich` | key | `asset.upload`, `asset.get`, `asset.download`, `asset.thumbnail`, `asset.delete`, `asset.search`, `asset.search_text`, `album.list`, `album.get`, `album.create`, `album.add_assets`, `album.remove_assets`, `person.list`, `server.statistics` | - | specification, 2026-12-23 |
| Infobip | `infobip` | key | `sms.send`, `sms.preview`, `sms.received`, `sms.reports`, `sms.log`, `bulk.get`, `bulk.move`, `bulk.state` | - | specification, 2026-12-23 |
| Instagram | `instagram` | token | `account.get`, `photo.prepare`, `video.prepare`, `carousel.prepare`, `container.get`, `media.publish`, `publishing.limit`, `media.list`, `comment.list`, `comment.reply` | - | documentation |
| Intercom | `intercom` | token | `contact.create`, `contact.get`, `contact.update`, `contact.search`, `contact.note`, `contact.tag`, `conversation.get`, `conversation.search`, `conversation.reply`, `conversation.close`, `ticket.create`, `tag.list`, `admin.list` | - | specification, 2026-12-23 |
| Iterable | `iterable` | key | `user.get`, `user.get_id`, `user.update`, `user.delete`, `user.subscriptions`, `event.track`, `event.list`, `email.send`, `sms.send`, `push.send`, `list.list`, `list.subscribe`, `list.unsubscribe`, `campaign.list`, `campaign.trigger` | - | specification, 2026-12-23 |
| Jenkins | `jenkins` | user and password | `job.list`, `job.get`, `job.build`, `job.buildWith`, `build.last` | - | documentation |
| Jira | `jira` | user and password | `issue.create`, `issue.get`, `issue.update`, `issue.delete`, `issue.search`, `issue.assign`, `transition.list`, `issue.transition`, `comment.create`, `comment.list`, `attachment.add`, `project.list`, `user.search` | - | specification, 2026-12-23 |
| Keycloak | `keycloak` | OAuth2 client | `user.create`, `user.get`, `user.update`, `user.delete`, `user.list`, `user.count`, `user.password`, `user.send_actions`, `user.logout`, `user.groups`, `group.add_user`, `group.remove_user`, `group.list`, `group.create`, `role.list` | - | specification, 2026-12-23 |
| Kit | `kit` | key | `subscriber.create`, `subscriber.get`, `subscriber.update`, `subscriber.list`, `subscriber.unsubscribe`, `tag.list`, `tag.create`, `tag.add`, `tag.remove`, `tag.subscribers`, `form.list`, `form.add`, `sequence.list`, `sequence.add`, `broadcast.list` | - | specification, 2026-12-23 |
| Klaviyo | `klaviyo` | key | `profile.create`, `profile.get`, `profile.update`, `profile.list`, `event.create`, `event.list`, `list.list`, `list.add` | - | specification, 2026-12-23 |
| LaunchDarkly | `launchdarkly` | key | `flag.list`, `flag.get`, `flag.create`, `flag.update`, `flag.delete`, `flag.statuses`, `project.list`, `environment.list`, `segment.list`, `member.list` | `change.event` | specification, 2026-12-23 |
| lemlist | `lemlist` | user and password | `campaign.list`, `campaign.get`, `campaign.start`, `campaign.pause`, `lead.list`, `lead.find`, `lead.add`, `lead.update`, `lead.pause`, `lead.resume`, `activity.list`, `contact.save`, `team.get`, `team.credits` | - | specification, 2026-12-23 |
| LINE | `line` | token | `message.push`, `message.reply`, `message.multicast`, `message.broadcast`, `profile.get`, `quota.get` | - | specification, 2026-12-23 |
| Linear | `linear` | key | `issue.create`, `issue.get`, `issue.update`, `issue.archive`, `issue.list`, `issue.search`, `comment.create`, `team.list`, `state.list`, `project.list`, `user.list` | - | specification, 2026-12-23 |
| LinkedIn | `linkedin` | OAuth2, token | `profile.get`, `post.create`, `post.update`, `post.delete`, `post.get`, `post.list` | - | documentation |
| Linode | `linode` | token | `instance.list`, `instance.get`, `instance.create`, `instance.delete`, `instance.boot`, `instance.reboot`, `instance.shutdown`, `domain.list`, `record.list`, `record.create`, `record.update`, `record.delete`, `volume.list`, `type.list`, `region.list` | - | specification, 2026-12-23 |
| Adobe Commerce (Magento) | `magento` | token | `order.list`, `order.get`, `order.comment`, `order.cancel`, `order.hold`, `order.invoice`, `order.ship`, `invoice.list`, `product.list`, `product.get`, `product.create`, `product.update`, `product.delete`, `stock.set`, `customer.list`, `customer.get`, `customer.create`, `category.list`, `store.list` | - | specification, 2026-12-23 |
| Mailchimp | `mailchimp` | token | `member.add`, `member.put`, `member.get`, `member.archive`, `member.list`, `member.tags`, `audience.list`, `campaign.create`, `campaign.content`, `campaign.send`, `campaign.list` | - | specification, 2026-12-23 |
| MailerLite | `mailerlite` | token | `subscriber.put`, `subscriber.get`, `subscriber.update`, `subscriber.delete`, `subscriber.list`, `group.list`, `group.create`, `group.subscribers`, `group.add`, `group.remove`, `campaign.list`, `campaign.create`, `campaign.schedule`, `field.list` | - | documentation |
| Mailgun | `mailgun` | user and password | `email.send`, `email.send_file`, `event.list`, `bounce.delete`, `unsubscribe.delete`, `domain.list`, `list.list`, `list.create`, `member.list`, `member.add`, `member.update`, `member.delete` | - | specification, 2026-12-23 |
| Mailjet | `mailjet` | user and password | `email.send`, `contact.create`, `contact.get`, `contact.update`, `contact.values`, `contact.list`, `contact.lists`, `list.create`, `list.list`, `list.contact`, `template.list`, `message.get`, `message.history`, `message.list` | - | specification, 2026-12-23 |
| Mastodon | `mastodon` | token | `post.create`, `post.get`, `post.context`, `post.update`, `post.delete`, `post.boost`, `post.favourite`, `media.upload`, `timeline.home`, `timeline.tag`, `account.posts`, `account.find`, `account.follow`, `account.me`, `notification.list`, `content.search` | - | documentation |
| Matrix | `matrix` | token | `message.send`, `message.list`, `message.redact`, `room.list`, `room.create`, `room.join`, `room.leave`, `room.find`, `room.members`, `state.set`, `file.upload`, `user.get`, `user.me` | - | specification, 2026-12-23 |
| Mattermost | `mattermost` | token | `post.create`, `post.get`, `post.update`, `post.delete`, `reaction.add`, `file.upload`, `channel.create`, `channel.direct`, `channel.by_name`, `channel.list`, `user.by_name`, `user.by_email` | - | specification, 2026-12-23 |
| Meilisearch | `meilisearch` | token | `document.search`, `document.list`, `document.get`, `document.put`, `document.update`, `document.delete`, `document.delete_filter`, `index.list`, `index.create`, `index.delete`, `settings.get`, `settings.update`, `task.get` | - | specification, 2026-12-23 |
| Metabase | `metabase` | key | `question.run`, `question.csv`, `question.get`, `question.list`, `dashboard.get`, `dashboard.create`, `collection.list`, `collection.create`, `database.list`, `user.create`, `user.list`, `content.search` | - | specification, 2026-12-23 |
| Microsoft Entra ID | `microsoft-entra-id` | OAuth2 client, OAuth2 | `user.create`, `user.get`, `user.update`, `user.delete`, `user.list`, `user.groups`, `user.license`, `user.sign_out`, `group.create`, `group.get`, `group.list`, `group.members`, `group.add`, `group.remove`, `license.list` | - | specification, 2026-12-23 |
| Microsoft Excel | `microsoft-excel` | OAuth2 | `sheet.list`, `sheet.create`, `sheet.delete`, `range.get`, `range.used`, `range.clear`, `table.list`, `table.create`, `column.list`, `row.list`, `row.add` | - | specification, 2026-12-23 |
| Microsoft OneNote | `microsoft-onenote` | OAuth2 | `page.create`, `page.get`, `page.content`, `page.delete`, `page.copy`, `page.list`, `page.search`, `section.create`, `section.list`, `notebook.create`, `notebook.list` | - | documentation |
| Microsoft Planner | `microsoft-planner` | OAuth2 | `task.create`, `task.get`, `task.update`, `task.delete`, `task.details`, `task.describe`, `task.list`, `task.mine`, `bucket.list`, `bucket.create`, `plan.list`, `team.list` | - | specification, 2026-12-23 |
| Microsoft Teams | `microsoft-teams` | OAuth2 | `message.send`, `message.reply`, `message.list`, `chat.send`, `chat.messages`, `chat.list`, `team.list`, `channel.list` | - | specification, 2026-12-23 |
| Microsoft To Do | `microsoft-todo` | OAuth2 | `task.create`, `task.update`, `task.get`, `task.list`, `task.delete`, `list.list`, `list.create` | - | specification, 2026-12-23 |
| Mixpanel | `mixpanel` | user and password | `event.count`, `event.names`, `event.properties`, `report.segmentation`, `report.insight`, `funnel.list`, `funnel.get`, `report.retention`, `cohort.list`, `profile.activity`, `profile.find` | - | specification, 2026-12-23 |
| Mixpanel events | `mixpanel-events` | user and password | `event.import`, `table.list` | - | specification, 2026-12-23 |
| Mollie | `mollie` | token | `payment.create`, `payment.get`, `payment.list`, `payment.cancel`, `refund.create`, `refund.list`, `link.create`, `link.get`, `customer.create`, `customer.get`, `customer.update`, `customer.list`, `customer.payments` | - | specification, 2026-12-23 |
| monday.com | `monday` | key | `item.create`, `item.get`, `item.update`, `item.move`, `item.archive`, `item.delete`, `subitem.create`, `update.create`, `board.items`, `board.get`, `board.list` | - | specification, 2026-12-23 |
| NetBox | `netbox` | token, key | `device.list`, `device.get`, `device.create`, `device.update`, `device.delete`, `site.list`, `address.list`, `address.create`, `address.update`, `address.delete`, `prefix.list`, `prefix.free`, `vlan.list`, `machine.list`, `machine.create` | - | specification, 2026-12-23 |
| Netlify | `netlify` | token | `site.list`, `site.get`, `deploy.list`, `deploy.get`, `form.list`, `submission.list` | - | specification, 2026-12-23 |
| Nextcloud | `nextcloud` | user and password | `share.create`, `share.list`, `share.delete`, `file.link`, `status.get`, `status.set`, `status.message`, `user.list`, `user.get`, `user.create`, `group.list` | - | specification, 2026-12-23 |
| Nextcloud Files | `nextcloud-files` | user and password | `file.upload`, `file.download`, `file.delete` | - | documentation |
| NocoDB | `nocodb` | key | `record.list`, `record.get`, `record.create`, `record.update`, `record.delete`, `record.count`, `table.list` | - | specification, 2026-12-23 |
| Nominatim | `nominatim` | - | `place.search`, `place.searchParts`, `place.reverse`, `place.lookup`, `server.status` | - | documentation |
| ntfy | `ntfy` | token | `message.send` | - | documentation |
| Okta | `okta` | key | `user.create`, `user.get`, `user.update`, `user.delete`, `user.list`, `user.groups`, `user.activate`, `user.suspend`, `user.unsuspend`, `user.reset_password`, `group.list`, `group.create`, `group.users`, `group.add_user`, `group.remove_user`, `log.list` | - | specification, 2026-12-23 |
| OneDrive | `onedrive` | OAuth2 | `drive.get`, `file.list`, `file.get`, `file.download`, `file.update`, `folder.create`, `file.delete` | - | specification, 2026-12-23 |
| Open-Meteo | `open-meteo` | - | `forecast.get`, `history.get`, `air.get`, `marine.get`, `elevation.get`, `place.search` | - | specification, 2026-12-23 |
| OpenWeather | `openweather` | key | `weather.get`, `forecast.get`, `air.get`, `air.forecast`, `air.history`, `place.find`, `place.zip`, `place.name` | - | documentation |
| Outlook | `outlook` | OAuth2 | `mail.send`, `mail.list`, `mail.get`, `mail.update`, `mail.delete`, `event.create`, `event.list`, `event.get`, `event.delete` | - | specification, 2026-12-23 |
| Paddle | `paddle` | token | `customer.list`, `customer.create`, `customer.get`, `customer.update`, `product.list`, `product.create`, `price.list`, `price.create`, `transaction.create`, `transaction.get`, `transaction.list`, `refund.create`, `subscription.list`, `subscription.get`, `subscription.cancel`, `subscription.pause`, `subscription.resume` | `transaction.changed` | specification, 2026-12-23 |
| PagerDuty | `pagerduty` | key | `incident.create`, `incident.get`, `incident.update`, `incident.note`, `incident.list`, `service.list`, `oncall.list`, `user.list` | `incident.new` | specification, 2026-12-23 |
| PayPal | `paypal` | OAuth2 client | `order.create`, `order.get`, `order.capture`, `capture.get`, `capture.refund`, `invoice.create`, `invoice.send`, `invoice.get` | - | specification, 2026-12-23 |
| Personio | `personio` | password | `employee.list`, `employee.get`, `employee.create`, `employee.update`, `employee.balance`, `attribute.list`, `absence.types`, `absence.list`, `absence.create`, `absence.delete`, `document.categories`, `document.upload` | - | specification, 2026-12-23 |
| Pi-hole | `pi-hole` | password | `summary.get`, `domain.top`, `client.top`, `query.list`, `blocking.get`, `blocking.set`, `domain.list`, `domain.add`, `domain.delete`, `domain.search`, `list.list`, `list.add`, `list.delete`, `list.update`, `group.list`, `client.list`, `client.add`, `client.delete`, `lease.list`, `message.list`, `dns.restart` | - | specification, 2026-12-23 |
| Pinecone | `pinecone` | key | `record.query`, `record.upsert`, `record.update`, `record.fetch`, `record.list`, `record.delete`, `index.stats`, `index.list`, `index.get`, `text.embed`, `text.rerank` | - | specification, 2026-12-23 |
| Pipedrive | `pipedrive` | key | `deal.create`, `deal.get`, `deal.update`, `deal.list`, `deal.search`, `person.create`, `person.get`, `person.update`, `person.search`, `organization.create`, `organization.search`, `activity.create`, `note.create` | - | specification, 2026-12-23 |
| Plaid | `plaid` | key | `link.create`, `token.exchange`, `item.get`, `item.remove`, `account.list`, `balance.get`, `transaction.sync`, `transaction.list`, `transaction.refresh`, `auth.get`, `identity.get`, `institution.search`, `institution.get`, `sandbox.create` | - | specification, 2026-12-23 |
| Plausible | `plausible` | token | `stats.query`, `event.create`, `site.list`, `site.get`, `goal.list` | - | documentation |
| PocketBase | `pocketbase` | key | `record.list`, `record.get`, `record.create`, `record.update`, `record.delete`, `file.download` | - | documentation |
| Portainer | `portainer` | key | `environment.list`, `environment.get`, `environment.counts`, `image.list`, `container.recreate`, `stack.list`, `stack.get`, `stack.file`, `stack.create`, `stack.clone`, `stack.update`, `stack.redeploy`, `stack.start`, `stack.stop`, `stack.delete`, `user.list`, `status.get` | - | specification, 2026-12-23 |
| PostHog | `posthog` | token | `query.run`, `flag.list`, `flag.get`, `flag.create`, `flag.update`, `person.list`, `person.get`, `annotation.create`, `annotation.list`, `insight.list`, `insight.get`, `cohort.list` | - | specification, 2026-12-23 |
| Postmark | `postmark` | key | `email.send`, `email.template`, `message.list`, `bounce.list`, `stats.get` | - | specification, 2026-12-23 |
| Pushbullet | `pushbullet` | key | `push.note`, `push.link`, `push.list`, `push.dismiss`, `push.delete`, `device.list`, `user.me` | - | documentation |
| Pushover | `pushover` | key | `message.send`, `user.check`, `receipt.get`, `receipt.cancel`, `receipt.cancel_tag`, `glance.update`, `group.list`, `group.get`, `group.create`, `group.add`, `group.remove`, `sound.list`, `limit.get` | - | documentation |
| Qdrant | `qdrant` | key | `point.query`, `point.upsert`, `point.get`, `point.scroll`, `point.count`, `point.delete`, `collection.create`, `collection.get`, `collection.list` | - | specification, 2026-12-23 |
| Quay | `quay` | token | `repository.list`, `repository.get`, `repository.create`, `repository.update`, `repository.delete`, `tag.list`, `tag.update`, `tag.delete`, `image.security`, `build.start`, `build.list`, `user.me` | - | specification, 2026-12-23 |
| QuickBooks Online | `quickbooks` | OAuth2 | `query.run`, `company.get`, `customer.get`, `customer.create`, `customer.update`, `invoice.get`, `invoice.create`, `invoice.void`, `invoice.pdf`, `payment.create`, `item.get`, `bill.create` | - | documentation |
| Radarr | `radarr` | key | `movie.list`, `movie.get`, `movie.lookup`, `movie.create`, `movie.delete`, `calendar.list`, `queue.list`, `missing.list`, `command.run`, `profile.list`, `folder.list`, `system.health` | - | specification, 2026-12-23 |
| Raindrop.io | `raindrop` | token | `bookmark.create`, `bookmark.get`, `bookmark.update`, `bookmark.delete`, `bookmark.list`, `collection.list`, `collection.nested`, `collection.create`, `collection.delete`, `tag.list` | - | documentation |
| Readwise | `readwise` | key | `highlight.create`, `highlight.get`, `highlight.update`, `highlight.delete`, `highlight.list`, `highlight.export`, `highlight.tag`, `book.list`, `review.get`, `document.save`, `document.list`, `document.update`, `document.delete` | - | documentation |
| Render | `render` | token | `service.list`, `service.get`, `service.restart`, `service.suspend`, `service.resume`, `service.scale`, `deploy.create`, `deploy.list`, `deploy.get`, `deploy.cancel`, `variable.list`, `variable.put`, `variable.delete`, `job.create`, `log.list`, `workspace.list` | - | specification, 2026-12-23 |
| Resend | `resend` | token | `email.send`, `email.get`, `email.list`, `contact.create`, `contact.list`, `domain.list` | - | specification, 2026-12-23 |
| Rocket.Chat | `rocket-chat` | key | `message.send`, `message.update`, `message.delete`, `message.get`, `message.react`, `message.search`, `channel.list`, `channel.get`, `channel.create`, `channel.invite`, `user.list`, `user.get`, `user.create`, `user.status` | - | specification, 2026-12-23 |
| S3-compatible storage | `s3-compatible` | AWS access key | `bucket.list`, `object.list`, `folder.list`, `object.get`, `object.put`, `object.copy`, `object.delete` | - | documentation |
| Sanity | `sanity` | token | `document.query`, `document.get`, `document.change`, `document.history`, `image.upload`, `file.upload` | - | documentation |
| Segment | `segment` | key | `user.identify`, `event.track`, `page.view`, `screen.view`, `user.group`, `user.alias`, `event.batch` | - | documentation |
| SendGrid | `sendgrid` | token | `mail.send`, `mail.template` | - | specification, 2026-12-23 |
| Sentry | `sentry` | token | `issue.list`, `issue.get`, `issue.update`, `issue.events`, `event.list`, `project.list`, `release.create`, `release.list`, `deploy.create` | - | specification, 2026-12-23 |
| Microsoft SharePoint | `sharepoint` | OAuth2 | `site.search`, `site.get`, `list.list`, `column.list`, `item.list`, `item.get`, `item.create`, `item.update`, `item.delete`, `drive.list` | - | specification, 2026-12-23 |
| Shodan | `shodan` | key | `host.get`, `host.search`, `host.count`, `domain.get`, `dns.resolve`, `dns.reverse`, `alert.list`, `account.plan` | - | specification, 2026-12-23 |
| Shopify | `shopify` | OAuth2 client, key | `product.list`, `product.get`, `product.create`, `product.update`, `order.list`, `order.get`, `order.update`, `customer.list`, `customer.create`, `customer.update`, `location.list` | - | specification, 2026-12-23 |
| Shortcut | `shortcut` | key | `story.create`, `story.get`, `story.update`, `story.delete`, `story.search`, `comment.create`, `comment.list`, `epic.create`, `epic.list`, `iteration.create`, `iteration.list`, `workflow.list`, `member.list` | - | specification, 2026-12-23 |
| Smartsheet | `smartsheet` | token | `sheet.list`, `sheet.get`, `sheet.create`, `sheet.delete`, `row.get`, `row.create`, `row.update`, `row.delete`, `column.list`, `comment.create`, `comment.list`, `content.search`, `report.get`, `user.me` | - | specification, 2026-12-23 |
| Snowflake | `snowflake` | key | `statement.run`, `statement.get`, `statement.cancel` | - | specification, 2026-12-23 |
| Snyk | `snyk` | key | `org.list`, `issue.list`, `issue.get`, `project.list`, `project.get`, `target.list`, `member.list`, `log.search`, `user.me` | - | specification, 2026-12-23 |
| Sonarr | `sonarr` | key | `series.list`, `series.get`, `series.lookup`, `series.create`, `series.delete`, `episode.list`, `calendar.list`, `queue.list`, `missing.list`, `command.run`, `profile.list`, `folder.list`, `system.health` | - | specification, 2026-12-23 |
| SparkPost | `sparkpost` | key | `email.send`, `email.template`, `email.schedule`, `email.cancel`, `event.list`, `template.create`, `template.get`, `template.preview`, `template.publish`, `template.delete`, `template.list`, `recipientList.create`, `recipientList.list`, `suppression.set`, `suppression.list`, `domain.list` | - | documentation |
| Spotify | `spotify` | OAuth2 | `player.get`, `player.play`, `player.pause`, `player.next`, `player.queue`, `player.devices`, `catalog.search`, `playlist.list`, `playlist.items`, `playlist.add`, `playlist.create` | - | specification, 2026-12-23 |
| Square | `square` | token | `customer.create`, `customer.get`, `customer.search`, `payment.list`, `payment.get`, `payment.refund`, `order.search`, `catalog.list`, `location.list` | - | specification, 2026-12-23 |
| Statuspage | `statuspage` | key | `incident.create`, `incident.update`, `incident.get`, `incident.list`, `incident.unresolved`, `incident.delete`, `component.list`, `component.create`, `component.update`, `subscriber.create`, `subscriber.delete`, `page.list` | - | specification, 2026-12-23 |
| Storyblok | `storyblok` | key | `space.get`, `story.create`, `story.get`, `story.update`, `story.publish`, `story.unpublish`, `story.delete`, `story.list`, `asset.list`, `asset.delete`, `component.list`, `datasource.list`, `datasource.entries`, `datasource.add` | - | documentation |
| Strapi | `strapi` | token | `document.create`, `document.get`, `document.update`, `document.delete`, `document.list`, `single.get`, `single.update`, `file.upload`, `file.get`, `file.list`, `file.delete` | - | documentation |
| Strava | `strava` | OAuth2 | `athlete.get`, `athlete.stats`, `activity.list`, `activity.get`, `activity.create`, `activity.update`, `activity.laps`, `activity.kudos`, `route.list`, `route.gpx`, `club.list`, `gear.get`, `segment.starred` | - | specification, 2026-12-23 |
| Stripe | `stripe` | token | `customer.create`, `customer.get`, `customer.update`, `customer.list`, `payment.create`, `payment.list`, `payment_link.create`, `refund.create`, `product.create`, `product.list`, `price.list`, `invoice_item.create`, `invoice.create`, `invoice.finalize`, `invoice.send`, `invoice.list`, `subscription.create`, `subscription.cancel`, `subscription.list`, `event.list`, `balance.get` | - | specification, 2026-12-23 |
| SumUp | `sumup` | token | `checkout.create`, `checkout.get`, `checkout.list`, `checkout.deactivate`, `customer.create`, `customer.get`, `customer.update`, `transaction.list`, `transaction.get`, `transaction.refund`, `payout.list`, `reader.list` | - | specification, 2026-12-23 |
| Supabase | `supabase` | key | `row.list`, `row.create`, `row.upsert`, `row.update`, `row.delete`, `function.call`, `file.upload`, `file.download`, `file.list`, `file.delete` | - | documentation |
| SurveyMonkey | `surveymonkey` | token | `user.get`, `survey.list`, `survey.get`, `survey.copy`, `survey.create`, `answer.list`, `answer.get`, `collector.list`, `collector.create`, `contact.lists`, `contact.create` | - | documentation |
| Telnyx | `telnyx` | token | `message.send`, `message.get`, `message.cancel`, `call.create`, `call.speak`, `call.transfer`, `call.hangup`, `fax.send`, `number.list`, `number.lookup`, `code.send`, `code.check`, `profile.list`, `balance.get` | - | specification, 2026-12-23 |
| HCP Terraform | `terraform-cloud` | token | `organization.list`, `project.list`, `workspace.list`, `workspace.get`, `workspace.lock`, `workspace.unlock`, `run.list`, `run.get`, `run.create`, `run.apply`, `run.discard`, `run.cancel`, `variable.list`, `variable.create`, `variable.update`, `variable.delete`, `state.current` | - | documentation |
| TMDB | `tmdb` | token | `movie.search`, `movie.get`, `movie.credits`, `movie.providers`, `movie.discover`, `movie.upcoming`, `genre.list`, `tv.search`, `tv.get`, `person.search`, `person.get`, `trending.list` | - | specification, 2026-12-23 |
| Todoist | `todoist` | token | `task.create`, `task.quick_add`, `task.get`, `task.update`, `task.close`, `task.reopen`, `task.delete`, `task.list`, `task.filter`, `project.list`, `project.create`, `comment.create` | - | specification, 2026-12-23 |
| Toggl Track | `toggl-track` | user and password | `user.get`, `workspace.list`, `entry.current`, `entry.list`, `entry.start`, `entry.create`, `entry.stop`, `entry.update`, `entry.delete`, `project.list`, `project.create`, `project.delete`, `client.list`, `client.create` | - | documentation |
| Traccar | `traccar` | token, user and password | `device.list`, `device.get`, `device.create`, `device.delete`, `position.list`, `report.route`, `report.trips`, `report.stops`, `report.summary`, `report.events`, `command.send`, `command.types`, `geofence.list`, `geofence.create` | - | specification, 2026-12-23 |
| Trello | `trello` | key | `card.create`, `card.get`, `card.update`, `card.delete`, `card.comment`, `card.attach`, `board.list`, `board.lists`, `board.cards`, `list.create`, `list.cards`, `search.query` | - | specification, 2026-12-23 |
| Twilio | `twilio` | user and password | `message.send`, `message.get`, `message.list`, `call.create`, `call.get`, `call.end`, `call.list`, `number.list` | - | specification, 2026-12-23 |
| Twitch | `twitch` | OAuth2 | `user.get`, `stream.list`, `stream.followed`, `stream.mark`, `channel.get`, `channel.update`, `follower.list`, `subscription.list`, `message.send`, `message.delete`, `announcement.send`, `chatter.list`, `user.unban`, `clip.list`, `clip.create`, `video.list`, `reward.list`, `reward.create`, `poll.list`, `poll.create`, `poll.end`, `channel.search`, `game.search` | - | documentation |
| Typeform | `typeform` | token | `form.list`, `form.get`, `response.list`, `response.delete`, `form.delete` | `response.new` | specification, 2026-12-23 |
| Typesense | `typesense` | key | `document.search`, `document.create`, `document.get`, `document.update`, `document.delete`, `document.delete_filter`, `collection.list`, `collection.get`, `collection.create`, `collection.delete` | - | specification, 2026-12-23 |
| UptimeRobot | `uptimerobot` | token | `monitor.list`, `monitor.get`, `monitor.update`, `monitor.pause`, `monitor.start`, `monitor.delete`, `incident.list`, `maintenance.list`, `maintenance.create`, `page.list`, `user.me` | - | specification, 2026-12-23 |
| Vercel | `vercel` | token | `deployment.list`, `deployment.get`, `deployment.redeploy`, `deployment.cancel`, `project.list`, `project.get`, `variable.list`, `variable.create` | - | specification, 2026-12-23 |
| VirusTotal | `virustotal` | key | `url.scan`, `url.get`, `url.rescan`, `url.comments`, `file.scan`, `file.get`, `file.rescan`, `file.comments`, `domain.get`, `domain.rescan`, `ip.get`, `analysis.get`, `search` | - | specification, 2026-12-23 |
| Vonage | `vonage` | user and password | `message.send`, `verify.start`, `verify.check`, `verify.cancel` | - | specification, 2026-12-23 |
| Weaviate | `weaviate` | token | `object.create`, `object.batch`, `object.get`, `object.update`, `object.delete`, `object.list`, `query.run`, `collection.list`, `collection.get`, `collection.create`, `collection.delete` | - | specification, 2026-12-23 |
| Cisco Webex | `webex` | token | `message.send`, `message.list`, `message.get`, `message.update`, `message.delete`, `room.list`, `room.get`, `room.create`, `room.delete`, `member.list`, `member.add`, `member.delete`, `person.list`, `person.me` | - | specification, 2026-12-23 |
| Webflow | `webflow` | token | `item.list`, `item.get`, `item.create`, `item.create_live`, `item.update`, `item.publish`, `item.delete`, `collection.list`, `collection.get`, `site.list`, `site.publish`, `page.list`, `form.list`, `submission.list`, `order.list` | - | specification, 2026-12-23 |
| WhatsApp Business | `whatsapp` | token | `message.send`, `message.template`, `message.image`, `message.document`, `message.location`, `message.interactive`, `message.react`, `media.get`, `template.list`, `number.list` | - | specification, 2026-12-23 |
| Wikipedia | `wikipedia` | key | `page.search`, `title.search`, `page.get`, `page.html`, `page.info`, `page.languages`, `page.media`, `page.history`, `file.get` | - | specification, 2026-12-23 |
| Wise | `wise` | token | `profile.list`, `rate.get`, `quote.create`, `quote.get`, `recipient.create`, `recipient.get`, `recipient.delete`, `recipient.list`, `transfer.create`, `transfer.fund`, `transfer.get`, `transfer.cancel`, `transfer.list`, `balance.list`, `activity.list` | - | specification, 2026-12-23 |
| WooCommerce | `woocommerce` | user and password | `order.list`, `order.get`, `order.create`, `order.update`, `order.note`, `product.list`, `product.get`, `product.create`, `product.update`, `customer.list`, `customer.create` | - | documentation |
| WordPress | `wordpress` | user and password | `post.create`, `post.get`, `post.update`, `post.delete`, `post.list`, `page.create`, `page.update`, `page.list`, `comment.create`, `comment.update`, `comment.list`, `media.upload`, `media.list`, `category.list`, `tag.list`, `user.me` | - | documentation |
| Workable | `workable` | token | `job.list`, `job.get`, `job.stages`, `candidate.list`, `candidate.get`, `candidate.create`, `candidate.comment`, `candidate.move`, `candidate.disqualify`, `member.list`, `event.list`, `employee.list`, `department.list`, `requisition.list` | - | specification, 2026-12-23 |
| Wrike | `wrike` | token | `task.list`, `task.listFolder`, `task.get`, `task.create`, `task.update`, `task.delete`, `comment.list`, `comment.create`, `time.list`, `time.create`, `folder.list`, `folder.create`, `space.list`, `contact.list`, `workflow.list`, `field.list` | - | specification, 2026-12-23 |
| X | `x` | OAuth2 | `post.create`, `post.get`, `post.delete`, `post.search`, `user.posts`, `user.get`, `user.me` | - | specification, 2026-12-23 |
| Xero | `xero` | OAuth2 | `organisation.list`, `contact.list`, `contact.get`, `contact.save`, `invoice.list`, `invoice.get`, `invoice.save`, `invoice.send`, `invoice.link`, `payment.list`, `payment.create`, `creditNote.list`, `transaction.list`, `account.list`, `item.list`, `item.save`, `report.profit`, `report.balance` | - | specification, 2026-12-23 |
| YouTrack | `youtrack` | token | `issue.find`, `issue.get`, `issue.create`, `issue.update`, `issue.delete`, `issue.command`, `comment.list`, `comment.create`, `time.list`, `time.create`, `project.list`, `user.list`, `user.me` | - | documentation |
| YouTube | `youtube` | OAuth2 | `video.search`, `video.get`, `channel.get`, `playlist.list`, `playlist.items`, `playlist.add`, `playlist.create`, `comment.list`, `video.popular`, `video.update`, `video.privacy`, `video.rate`, `video.delete`, `thumbnail.set`, `channel.mine`, `playlist.delete`, `playlist.remove`, `comment.create`, `comment.reply`, `subscription.list` | - | specification, 2026-12-23 |
| Zendesk | `zendesk` | user and password, token | `ticket.create`, `ticket.get`, `ticket.update`, `ticket.comment`, `ticket.list`, `ticket.comments`, `search.query`, `user.put`, `user.search` | - | specification, 2026-12-23 |
| Zoho CRM | `zoho-crm` | OAuth2 | `record.list`, `record.get`, `record.create`, `record.update`, `record.upsert`, `record.delete`, `note.create`, `note.delete`, `user.list`, `module.list` | - | specification, 2026-12-23 |
| Zoom | `zoom` | OAuth2 client | `meeting.create`, `meeting.get`, `meeting.update`, `meeting.delete`, `meeting.list`, `meeting.end`, `meeting.participants`, `registrant.add`, `registrant.list`, `recording.list`, `recording.get`, `recording.delete`, `webinar.create`, `user.create`, `user.get`, `user.list` | - | specification, 2026-12-23 |
| Zulip | `zulip` | user and password | `message.send`, `message.list`, `message.get`, `message.update`, `message.delete`, `reaction.add`, `channel.list`, `channel.subscribe`, `channel.leave`, `topic.list`, `user.list`, `user.get` | - | specification, 2026-12-23 |
<!-- end -->
<!-- vale on -->

## 3. Services that stay out

These services do not fit the format now:

| Service | Reason |
|---|---|
| The regions of AWS in China and the ones of AWS GovCloud | the hosts have another domain or another partition |
| OVHcloud | each request has a signature of its own, with SHA-1 |
| Amplitude | the events have the key in the body, but the reports need Basic authentication with a second secret |
| SeaTable | the login of a base is a `GET` with a token in a header. A `session` login sends a `POST` with a body |
| The public server of Nominatim | its usage policy does not permit it for a tool of this type. The Connector is for a server of your own |
| Tado | no official documentation of the API |
| Uptime Kuma, Namecheap | no official HTTP API with JSON |

For these services, we found no source that the author can use:

| Service | Reason |
|---|---|
| Salesforce | the documentation refuses an automatic reader (HTTP 403) |
| Vultr | the documentation refuses an automatic reader (HTTP 403, test for robots) |
| Scaleway Object Storage | the documentation refuses an automatic reader (HTTP 403). The Connector "S3 compatible storage" does not name it |
| ServiceNow | the page of the documentation stays empty, also in a browser |
| Philips Hue | the documentation needs an account |
| Paperless-ngx, Pexels | the documentation refuses the request (HTTP 403) |
| urlscan | we did not find the address of the specification |
| Jellyfin | the documentation does not give the format of its `Authorization` header |
| Matomo | the documentation does not permit a copy |

Opsgenie stays out because Atlassian ends the service.

These parts of the services in the table stay out:

| Service | Part | Reason |
|---|---|---|
| Contentful | change of one field | the documentation refuses an automatic reader (HTTP 429). The format can send this body (D58) |
| Directus | filters of a list | an object in the query with more than one level |
| Excel | write of a range of cells | the specification does not have it: use the rows of a table |
| GoCardless | key against a double payment | the specification does not have the header `Idempotency-Key` |
| Google Cloud Storage | change of the properties of a file | it needs a scope with full control |
| Help Scout | Trigger | the id of a new Webhook is only in a header of the response |
| Metabase | a query that is not saved | the specification gives more than one form of the query, with internal names |
| Nextcloud | list, make and move of folders | WebDAV has its own methods |
| Shodan | new scan, new alert | the specification has a number for the list of addresses, and no properties for an alert |
| Strapi | filters of a list | an object in the query with more than one level |
| UptimeRobot | new monitor | the specification requires headers that it does not explain |
| VirusTotal | new comment, vote | the specification says that the body is a text, but it is an object |
| Webex | Trigger | the signature uses SHA-1 |
| Wise | statement of a balance | in many countries it needs a second proof of the person (SCA) |
| Linode, BigCommerce orders, Quay | all the pages in one Msg | the documentation does not say what comes after the last page, so a list gives one page |
| Amazon S3 | new bucket, tags and versions of a file | the body of the request is XML |
| Amazon SNS | attributes of a message | the names of the parameters have a number for each attribute |
| Facebook Pages | the token of a Page | it comes from an exchange that the user does one time, as the text of the Connector says |
| Instagram | a new token after 60 days | the exchange has the token in the URL, so the user makes a new token |
| Jenkins | more than the start and the read of a job | the official page has only this part. Each server has the other pages |
| LinkedIn | images, comments, a login of more than 60 days | the address of an upload comes from a response, and the other parts are only for approved partners |
| Mixpanel | export of the events, change of a profile | the export has a third host for each region, and a profile needs the token of the project in the body |
| QuickBooks | send an invoice by email | the request needs a `Content-Type` without a body |
| Snowflake | login with a key pair | it needs a signed JWT |
| Workable | all the pages of the members, events and employees | the documentation does not give the next page |
| YouTube | upload of a video | the body is too large for a Msg |
| Crisp, SumUp | all the pages in one Msg | the page is a part of the path (Crisp), or the next page is a query string without an address (SumUp) |

A Connector for a server of your own needs HTTPS (`connectors.md` §3.4, "A host that comes from the Account"). This applies to Immich, Sonarr, Radarr, AdGuard Home, Traccar, Strapi, Pi-hole, Portainer, Jenkins, Nominatim, Consul, Vault and MinIO.

A next wave can have these services. The author did not examine all their documentation.

| Domain | Services |
|---|---|
| Messages and media | Reddit, Vimeo |
| Development | Azure DevOps, Databricks, Fastly, Heroku, New Relic, SonarQube, Travis CI |
| Work and people | Greenhouse, Lever, Teamwork |
| Marketing and events | Beehiiv, Eventbrite, Jotform |
| Home | Netatmo |

Some services of the Catalog have a Webhook that we cannot use as a Trigger. Linear, Sentry, Asana, ClickUp, Calendly and Typeform make the secret or use another form of signature. The Typeform Trigger is a Poll.
