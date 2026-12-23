# Palette management

## 1. Summary

The **Manage palette** dialog of the Editor uses the `/nodes` routes of the Admin API. PNeX Flow links its Node types into the binary (D5). The Registry keeps the Module list of these Node types, as Upstream `registry.js` (D22). So the Admin API lists the Node sets, gives their Editor HTML and their message catalogs, and enables or disables them. Subflow modules are JSON, so the Registry loads them from `<userDir>/node_modules` (D23). The Admin API does not install or remove a module: these operations need npm and the Node.js module loader.

## 2. Concepts

- **Module**: the package of a Node type, `MetaNode::module`. The core Nodes are in `node-red`. A Plug-in uses its crate package name, a Subflow module its package name.
- **Node set**: a group of Node types of one module, `<module>/<set>` (`MetaNode::red_id`). The Admin API enables and disables Node sets.
- **Module list**: the modules of the Registry with their Node sets, as the JSON objects of Upstream (`TypeRegistry`, `crates/core/src/runtime/registry/type_registry.rs`).
- **Subflow module**: a package whose Node is a Subflow in a JSON file. Its Node type is `meta.type` of the Subflow, else `sf:<id>`.
- **Node states file**: `<userDir>/.config.nodes.json`, the enabled state of each Node set, as Upstream.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    linked[Linked Node types] --> builder[RegistryBuilder]
    modules[userDir/node_modules] -->|Subflow modules| builder
    builder --> list[Module list]
    editor[Editor] -->|PUT /nodes/module/set| admin[Admin API]
    admin --> list
    admin -->|save| states[.config.nodes.json]
    states -->|load at start| list
    list -->|enabled types| engine[Engine]
```

## 3. Operation

### 3.1 Start

1. `RegistryBuilder::with_builtins` collects the linked Node types (`#[flow_node]`).
2. `RegistryBuilder::with_palette_lists` applies `externalModules.palette.allowList` and `denyList` of the `[web]` table. A module other than `node-red` that the lists refuse is not in the Registry, as Upstream.
3. `RegistryBuilder::with_subflow_modules_dir` reads the packages of `<userDir>/node_modules` and of its `@scope` directories. A package whose `node-red.nodes` are all `.json` files is a Subflow module. A Node-RED package with a JavaScript Node is not loaded: the log says it.
4. With the feature `nodes_connectors`, `RegistryBuilder::with_connectors_dir` reads the Manifests of `<userDir>/connectors` (`connectors.md` §3.3).
5. `RegistryBuilder::build` adds the modules to the Module list: `node-red` first, then the other modules by name. When two Node sets have a Node type of the same name, the first one keeps it. The other Node set gets the error `type_already_registered` and none of its Node types. `GET /nodes` shows this error.
6. `App::new` reads the Node states file and disables the Node sets that it marks `enabled: false`. A missing file changes nothing.

`RegistryBuilder::register` is for an Embedder: it replaces a Node type of the same name.

### 3.2 Enable and disable

`PUT /nodes/<module>/<set>` with `{"enabled": false}` disables a Node set. The Admin API refuses it with `type_in_use` when the flows use one of its types. Then it saves the Node states file and sends the `notification/node/disabled` message on `/comms`. `PUT /nodes/<module>` does the same for each Node set of the module.

`Registry::get` does not give the types of a disabled Node set. A deploy that uses one of them has missing types: the Engine does not start the flows, as Upstream (`compatibility.md` §6). When a missing type moved out of the Node-RED core, the log names its module (Upstream `deprecated.js`). `GET /nodes` without `Accept: application/json` gives the Editor HTML of the enabled Node sets only.

### 3.3 Subflow modules

The Editor gets a generated Node definition for each Subflow module (Upstream `subflow.js`), after the `red-module` marker of its Node set. Before the Engine reads a flow configuration, `RegistryHandle::expand_subflow_modules` changes each Node of a Subflow module type into an instance of its Subflow. The properties of the Node become the env of the instance. A property with `ui.type = "conf-types"` and the value `${NAME}` reads the setting `NAME` of the flow of the instance, as Upstream. `flows.json` does not change.

### 3.4 Icons and examples

The icons of `<userDir>/lib/icons` (`.png`, `.gif`, `.svg`) belong to the `node-red` module, as Upstream. An icon that a module does not have comes from the `node-red` icons. The `examples` library lists only the modules with an example flow.

## 4. Requirements

1. `GET /nodes`, `GET /nodes/<module>` and `GET /nodes/<module>/<set>` must give the same `enabled` state.
2. A `PUT` without `enabled` must give HTTP 400, `invalid_request`.
3. An unknown module or Node set must give `not_found`: HTTP 404 for a `GET`, HTTP 400 for a `PUT` (Upstream status).
4. The state of a Node set must stay after a restart.
5. `POST /nodes` and `DELETE /nodes/<module>` must never answer a success.
6. A Node type must belong to one Node set only. A conflict must show as the `err` of the other Node set.
7. A Node of a Subflow module type must run the Subflow of the module.
8. The Node sets of a Plug-in must have the names of the `node-red.nodes` keys of the Upstream package. For example, `node-red-node-serialport/serialport` has the four serial Node types.

## 5. Decisions

- **D5 Static Node registration** (`overview.md`).
- **D8 Fail loudly**.
- **D22 Module list as Upstream** (`overview.md`).
- **D23 Subflow modules from the user directory** (`overview.md`).

## 6. Interfaces

| Route | Behaviour |
|---|---|
| `GET /nodes` | Node sets (`Accept: application/json`), else the Editor HTML and the help of the Nodes in the language of the request |
| `GET /nodes/messages` | message catalogs of the Node sets of the Plug-ins |
| `GET /nodes/<module>`, `GET /nodes/<module>/<set>` | module or Node set, HTTP 404 `not_found` when unknown |
| `GET /nodes/<module>/<set>/messages` | message catalog of the Node set |
| `PUT /nodes/<module>`, `PUT /nodes/<module>/<set>` | `{"enabled": bool}`, see §3.2 |
| `POST /nodes` | HTTP 400, `not_supported` (no npm). Without `module`: HTTP 400, `invalid_request` |
| `DELETE /nodes/<module>` | HTTP 400, `Unrecognised module: <module>` (a linked module is not a user module). Unknown module: HTTP 404 |
| `GET /icons` | the icon files of each module, with `<userDir>/lib/icons` in `node-red` |
| `GET /resources/<module>/<path>` | a file of `nodes/<module>/resources` in the static directory. A path that leaves it: HTTP 404 |

Settings (`[web]`): `GET /settings` gives `externalModules.palette.allowInstall` and `allowUpload` as `false`, so the Editor shows no install action. `externalModules.palette.allowList` and `denyList` select the modules at start (§3.1).

The Rust interfaces are in `crates/core/src/runtime/registry/`:

| Item | Use |
|---|---|
| `Registry::types()` | the Module list (`TypeRegistry`), `None` for a Registry without one |
| `RegistryBuilder::with_palette_lists`, `with_subflow_module`, `with_subflow_modules_dir` | see §3.1 |
| `RegistryHandle::expand_subflow_modules` | see §3.3 |
| `registry::builtins()` | the linked Node types |
