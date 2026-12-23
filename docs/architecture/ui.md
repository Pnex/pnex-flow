# UI

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| The App as a desktop application | `packaging.md` |
| UI rules of the target style | pnex-rust `CLAUDE.md` (UI, i18n and UI lexicon sections), pnex-rust `docs/architecture/design-system.md` |

## 1. Summary

PNeX Flow has two user interfaces. The App is the default one (D35). It is a Dioxus application in `ui/`, with the style and the components of pnex-rust (D10). It shows the deployed Flows and the Node types, and its flow editor changes and deploys a Flow. It also shows the history of the Executions. The Editor is the Node-RED web editor, at `/?editor`. We keep it as it is, and we do not extend it. Section 7 gives what the App does not have.

## 2. Concepts

- **Editor**: the Node-RED web editor, built from `3rd-party/node-red` into `target/ui_static` by `build.rs`, served at `/?editor`.
- **Admin API**: the HTTP routes that the Editor and the App call (`crates/web/src/api.rs`). They follow the Node-RED Admin API contract.
- **App**: the Dioxus 0.8 web application in `ui/` (crate `pnex-flow-ui`), under the path `/app`.
- **Shell**: the frame of the App: the rail with the logo and the navigation, and the page.
- **Primitive**: a shared component or class of the pnex-rust design system (`components/ui.rs`, `components/icons.rs`, `style/`).

```mermaid
---
config:
  layout: elk
---
flowchart LR
    browser[Browser] -->|/ and /app/| app[App]
    browser -->|/?editor| editor[Editor]
    editor --> admin[Admin API]
    app --> admin
    admin --> engine[Engine]
    app -.->|opens| editor
```

## 3. Operation

### 3.1 Editor

`build.rs` copies the Editor files and the Node-RED locales to `target/ui_static`. The binary serves them and the Admin API on one address (default `127.0.0.1:1888`). With `--headless`, the binary serves nothing.

### 3.2 App

`task ui` builds the App into `ui/dist`. Then `cargo build` copies it to `target/ui_static/app`, and the binary serves it at `/app/`. Without `ui/dist`, the build shows a warning, `/app/` answers 404 and `/` opens the Editor. The `app_ui` feature is on by default. A minimal build can remove it.

`/` redirects to `/app/`. A query opens the Editor: `/?editor`, or the `access_token` that a login returns. The Editor makes its addresses from the path `/`, so it does not have a path of its own.

The binary serves only the pages of the App under `/app`, not all of `/app/*`. The other paths stay free for the `http in` Nodes. A new page of the App needs its route in `create_editor_routes` (`crates/web/src/api.rs`).

With a `httpAdminRoot` such as `/red`, the App is at `/red/app/`. The build has `/app/` in its files. The server puts the root in front of it in the page and in the JavaScript. A `meta` element (`pnex-admin-root`) gives the root to the App.

The flow editor of the App has the canvas style of pnex-rust. It keeps each Node as raw JSON, so a deploy does not lose a property. The Node types, their ports and their default values come from the `registerType` calls in the HTML of `GET /nodes`. A Flow that another user deployed first gives a conflict (HTTP 409), and the App does not overwrite it.

The properties of a Node are a form or JSON text. The form comes from the properties of the Node and from the `defaults` of its type, so each Node type has one. The JSON type of a value gives its field: text, number, checkbox, or JSON for a list or an object. A property that refers to a configuration Node is a list of the Nodes of that type. The labels and the fixed lists of values come from the form of the Editor, in English or in French. The examples in the empty fields, the fields of several lines and the order also come from this form. A property without a label there shows its name in the Flow file. The rules of `switch` and `change` and the environment variables are tables. The user can add, remove and move up a row. The wires of a `switch` follow their rules. A property that gives the type of another one, such as `propertyType`, is a list. The tools of an `ai agent` Node are check boxes.

A Connector has its own form, for its Node, its trigger Node and its Account (`connectors.md` §3.3). It shows only the fields of the selected Operation, and only the credentials of the selected login. An Account with an OAuth2 login has the button **Log in**, which needs a deployed Account.

The palette, the canvas and the form show the name of a Node type from the palette of the Editor, such as `Airtable`. The search also finds the type. A click or the Enter key adds a Node in the middle of the canvas. The user can also drag it to its place, with a mouse or a finger. On a touch screen, start with a horizontal move, because a vertical move scrolls the list. A drop out of the canvas adds nothing.

The form also has the credentials of the Node, such as the password of a broker. The App sends only the changed ones, with the next deploy. A saved password shows as a mark, because the runtime never sends it back. An empty field deletes the value. The JSON text never shows a credential.

A form with changes stays open until the user applies or discards them, as in the Editor. A field with a wrong JSON text blocks **Apply**. A click on the canvas, a deploy or an undo does not close such a form.

The changes that are not deployed stay when the user goes to another page of the App. The Flows page then shows them, with a button to continue and one to discard. A reload of the page loses them, and the browser asks first.

The Tab key goes to each Node and each group. Enter opens its properties.

An environment variable of the type `cred` is a credential too. Its value is not in the Flow file, and the App never shows a saved one. The panel **Configuration** opens the global variables, which are in the `global-config` Node.

The user creates or opens a configuration Node from the property that refers to it. The button **Configuration** lists all of them, with the number of Nodes that use each one. The App does not delete a configuration Node while a Node uses it.

The user creates a Flow on the Flows page, and a Flow or a subflow in the flow editor. The pencil button opens the properties of the open one, and can delete it. The App does not delete the last Flow, a locked Flow, or a subflow that a Node uses.

The user can undo and redo the last 50 changes, also after a deploy. An undo opens the Flow that it changes. It does not bring back the credentials of a deleted Node.

The list at the top of the flow editor opens another Flow or a subflow. The changes that are not deployed stay. In a subflow, the canvas also shows the input, the outputs and the status port. When the user adds or removes a port, the App changes the wires of the Nodes that use the subflow. The palette lists the subflows. It omits a subflow that would hold itself.

The canvas shows the groups, with their name and their colours. When the user moves a group, all its Nodes move. A Node that the user drops in a group joins it. The panel of a Node can create a group around it, or take it out of its group. When the user removes a group, its Nodes stay.

The flow editor is connected to `/comms`. It shows the status of each Node and, in the debug panel, the last 100 messages of all `debug` Nodes. The button of an `inject` Node starts it. A Node with a change that is not deployed cannot start, as in the Editor. When the connection closes, the App shows a warning and tries again each 2 seconds.

The Flows page can start and stop the Flows when the runtime has `runtimeState.enabled` and `runtimeState.ui`.

With `adminAuth`, the App shows a login form when the runtime refuses a request or the token. The form is over the page, so the changes that are not deployed stay. The App keeps the token where the Editor keeps it (`auth-tokens` in localStorage), so one login is for both. The Shell has a logout button.

The Executions page shows the history of `executions.md`. The button **Run again** asks first: the Flow runs as it is deployed now, and its effects happen again. When the Execution cannot run again, the button is disabled and the page gives the reason. The page reads an Execution that runs each second. If the runtime answers HTTP 404, the page says that the history is off and how to enable it.

The Desktop application (`packaging.md`) uses the same components. There, the settings and the token are in a file, the requests and `/comms` come from Rust, and the Editor opens in a second window. The code that differs has `cfg(target_arch = "wasm32")` or the feature `desktop`.

The theme button of the Shell changes between auto, light and dark. Auto follows the setting of the operating system. The browser keeps the choice.

| Route | Page | Admin API |
|---|---|---|
| `/app/` | Flows: tabs and subflows, node count, status, revision, runtime state | `GET /flows` (v2), `GET` and `POST /flows/state`, `GET /settings` |
| `/app/editor?flow=<id>` | Flow editor of the App: move, wire, add, change and delete the Nodes of one Flow, then deploy. Status, `debug` messages and `inject` | `GET /flows` (v2), `GET /nodes` (HTML), `GET /credentials/{type}/{id}`, `POST /flows` (v2, with `rev`), `POST /inject/{id}`, `/comms` |
| `/app/nodes` | Nodes: Node types, module, version, state, with a filter | `GET /nodes` |
| `/app/executions?flow=<id>&status=<status>` | Executions: the last 100, with a filter on the Flow and the status | `GET /executions`, `GET /flows` (v2) |
| `/app/executions?id=<id>` | One Execution: its Nodes, its errors, its start Msg, and the button to run it again | `GET /executions/{id}`, `POST /executions/{id}/run` |
| all | Login form and logout | `GET /auth/login`, `POST /auth/token`, `POST /auth/revoke` |
| link | Flow editor: opens the Editor at `/?editor`, or at `/?editor#flow/<id>` | none |

The App copies the Primitives of pnex-rust (D13). A change to a Primitive goes into pnex-rust first, then into `ui/`. The texts are in `ui/locales/en-US.ftl` and `fr-FR.ftl`, with the same keys (test `locales_have_the_same_keys`). The texts of the Desktop application are in `desktop-en-US.ftl` and `desktop-fr-FR.ftl`, out of the web build.

To work on the App:

1. Start `pnex-flow` on `127.0.0.1:1888`.
2. In `ui/`, build the CSS: `bun install`, then `bun run css:build`.
3. In `ui/`, start `dx serve --platform web --port 8099`. The `[[web.proxy]]` entries of `Dioxus.toml` send the Admin API calls to the runtime.
4. Open `http://127.0.0.1:8099/app/`. If a deploy gives HTTP 403, or the App shows no connection, set `httpAdminCors.origin` to `http://127.0.0.1:8099` in the `[web]` table of the runtime (origin check, `overview.md` §3.7).

`ui/` is a separate cargo workspace with its own `rust-toolchain.toml` (`stable` and `wasm32-unknown-unknown`). `cargo build --all` at the root does not compile it.

## 4. Requirements

1. All that the Editor can produce must work or fail loudly (D8).
2. The App must follow the UI rules of pnex-rust: style, Primitives, i18n in `en-US` and `fr-FR`, lexicon.
3. The App must call only the Admin API, with the Node-RED contract. It must not depend on a deviation of PNeX Flow from that contract. The routes of `executions.md` are the one addition: the App must work without them, and the page must say that they are absent.
4. Each visible text of the App must come from `t!`, with its key in the two locale files.

## 5. Decisions

- **D9 Node-RED Editor for flow design**: replaced by D35.
- **D10 Dioxus App in the pnex-rust style**: Dioxus 0.8 web, same versions as pnex-rust (`dioxus =0.8.0-alpha.4`, `dioxus-i18n =0.7.0-alpha.1`).
- **D13 The App copies the pnex-rust Primitives**: pnex-rust vendors PNeX Flow, so a dependency from PNeX Flow to pnex-rust is circular. We copy the files.
- **D14 Two paths, one address**: the App at `/app`, the Editor and the Admin API at the root, so the Node-RED contract stays unchanged.
- **D35 The App is the default flow editor**: `/` opens the App. The Editor stays at `/?editor`, as it comes with the Node-RED release. We do not extend it.

## 6. Interfaces

| File | Content |
|---|---|
| `ui/Dioxus.toml` | name, `base_path = "app"`, proxies of `dx serve` |
| `ui/src/api.rs` | Admin API client and `summarize` (Flow table) |
| `ui/src/flow.rs` | Flow model of the flow editor |
| `ui/src/connector.rs` | Form model of the Connectors |
| `ui/src/auth.rs` | Session of `adminAuth`: token, login form, logout |
| `ui/src/comms.rs` | Client of `/comms`: Node status and `debug` messages |
| `ui/src/native.rs`, `desktop.rs`, `engine.rs` | Desktop application (`packaging.md`) |
| `ui/src/pages/` | Shell, Flows, Nodes, Executions, flow editor |
| `ui/src/components/` | Primitives copied from pnex-rust |

## 7. Remaining work

- Flow editor of the App: add, remove and select a Wire, and move a Node, with the keyboard.
- Property form of the App: the Back button of the browser closes a form that has changes to apply, without a question.
- Property form of the App: a table for the other lists, such as the message properties of `inject`. They are JSON text today.
- Property form of the App: hide the fields that another field makes useless, as the scripts of the Editor do. Examples: `tls` without TLS, and the credentials of the other logins of `nats-server`.
- Property form of the App: show a value and its type in one field for all Nodes, as for the Connectors.
- A configuration Node without a name shows its id. The Editor shows its host or its model. Only an Account shows the name of its service.
- Canvas of the App: a status such as `node-red:common.status.connected` is not translated.
