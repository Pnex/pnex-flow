# Roadmap

| Topic | Doc |
|---|---|
| Lexicon and decisions | `overview.md` §2, §5 |

## 1. Summary

This page says what comes next. It does not tell what is done: git keeps that. Each domain has one line and a link to the "Remaining work" section of its doc.

## 2. Phases

```mermaid
---
config:
  layout: elk
---
flowchart LR
    p0[P0 Fork and docs] --> p1[P1 Audit debt]
    p1 --> p2[P2 Node-RED upgrade]
    p2 --> p3[P3 Dioxus App]
    p2 --> p4[P4 Connectors]
```

| Phase | Content | Exit test |
|---|---|---|
| P0 Fork and docs | rename, `main` branch, docs base, graphify | done when CI is green on `main` |
| P1 Audit debt | remove the faked behaviours of the audit | done: `2026-12-12-audit-closure.md` |
| P2 Node-RED upgrade | move `3rd-party/node-red` to the latest release (D12) | done: `2026-12-22-upgrade-5.0.12.md` |
| P3 Dioxus App | App in `ui/` (D10): the pages and the flow editor are done. The rest is in `ui.md` §7 | App deploys a Flow without the Editor |
| P4 Connectors | online services, databases, triggers and AI as Nodes (D35), in the lots C1 to C6 of `connectors.md` §3.8 | each lot passes its exit test and has a benchmark |

## 3. Domains

| Domain | Next | Doc |
|---|---|---|
| Compatibility | serial test on a device | `compatibility.md` §7 |
| Streaming | NATS tests in CI, SASL and TLS tests | `streaming.md` §7 |
| Databases and mail | benchmark, OAuth2 for mail | `databases.md` §7 |
| Connectors | benchmarks of the lots C1 to C3, then the next waves of lot C4 | `connectors.md` §3.8 |
| Performance | threads of a `function` Node that reads the Context | `performance.md` §6 |
| UI | port the pnex-rust flow editor (`crates/pnex-frontend/src/components/flow_editor`) to the Admin API: `GET /flows`, `POST /flows` with `rev`, the `debug` messages of `/comms`, `POST /inject/{id}`, `POST /flows/state` | `ui.md` |
| Licensing | legal check | `licensing.md` §6 |

## 4. Open choices for the user

- App: the Dioxus flow editor replaces the Editor, or the Editor stays as a fallback (`ui.md`).
- Detach the GitHub repository from the `oldrev/edgelinkd` fork network.
