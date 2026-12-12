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
```

| Phase | Content | Exit test |
|---|---|---|
| P0 Fork and docs | rename, `main` branch, docs base, graphify | done when CI is green on `main` |
| P1 Audit debt | remove the faked behaviours of the audit | done: `2026-12-12-audit-closure.md` |
| P2 Node-RED upgrade | move `3rd-party/node-red` to the latest release (D12) | Coverage report without new `-`/`+` pairs, CI green |
| P3 Dioxus App | App in `ui/` (D10): Flows and Nodes pages done, then served by the binary, then the flow editor port | App deploys a Flow without the Editor |

## 3. Domains

| Domain | Next | Doc |
|---|---|---|
| Compatibility | Node-RED upgrade, serial test on a device | `compatibility.md` §7 |
| UI | serve `ui/dist` from the binary at `/app`, with a feature to remove it from minimal builds. Port the pnex-rust flow editor (`crates/pnex-frontend/src/components/flow_editor`) to the Admin API: `GET /flows`, `POST /flows` with `rev`, the `debug` messages of `/comms`, `POST /inject/{id}`, `POST /flows/state` | `ui.md` |
| Licensing | legal check | `licensing.md` §6 |

## 4. Open choices for the user

- App: the Dioxus flow editor replaces the Editor, or the Editor stays as a fallback (`ui.md`).
- Which Node-RED release is the target of P2.
- Detach the GitHub repository from the `oldrev/edgelinkd` fork network.
- Process environment: PNeX Flow does not give the environment variables of the process to the flows (SEC-3). Node-RED gives them. An embedder can give them with `RedEnvStoreBuilder::with_process_env`. Choose if the default stays, or if the default becomes the Upstream behaviour.
