# Licensing

| Topic | Doc |
|---|---|
| Trademark check | `docs/journal/2026-12-10-hard-fork.md` |

## 1. Summary

PNeX Flow is under the Apache License 2.0, as EdgeLinkd and Node-RED are. We keep the copyright notices of EdgeLinkd and of Node-RED, and we give their attribution in `NOTICE`. "Node-RED" is a registered trademark of the OpenJS Foundation. So the product name does not contain it (D3). This is not legal advice.

## 2. Concepts

- **Attribution**: the copyright notices and the `NOTICE` file that the Apache License 2.0 §4 requires us to keep.
- **Mark**: a trademark of the OpenJS Foundation. Node-RED® and the Node-RED logo™ are Marks.
- **Descriptive use**: a use of a Mark that says what our product works with, for example "compatible with Node-RED".

## 3. Operation

| Part | Origin | License | What we keep |
|---|---|---|---|
| Runtime (`crates/`, `src/`) | EdgeLinkd, Li Wei and contributors | Apache-2.0 | `Copyright` lines in the source files, `LICENSE`, `NOTICE` |
| Editor and Node HTML (`3rd-party/node-red`) | OpenJS Foundation and contributors | Apache-2.0 | the submodule as it is, `NOTICE`, About text |
| Extra Node HTML (`3rd-party/node-red-nodes`) | OpenJS Foundation and contributors | Apache-2.0 | the submodule as it is |
| Encoding tables | iconv-lite | MIT | the MIT notice in the generated tables |
| Template renderer (`crates/core/src/text/mustache.rs`) | mustache.js | MIT | the MIT notice in the file |
| Timers and `console` of the scripts (`function/host_globals.rs`) | `rquickjs-extra`, Emile Fugulin | Apache-2.0 | the notice in the file |
| Desktop application: Dioxus, `tao`, `wry`, `muda` | their authors | MIT or Apache-2.0 | `Cargo.lock` of `ui/` |
| WebKitGTK, GTK 3 (Linux) | their authors | LGPL | not in the Bundles: the system gives them |
| WebView2 (Windows) | Microsoft | Microsoft terms | not in the Bundles: the installer gets it |
| Loader of the AppImage | AppImage project | MIT | not changed |
| Base of the Docker image | Debian | the license of each package | `/usr/share/doc` in the image |

## 4. Requirements

1. Do not remove or change a `Copyright` line of EdgeLinkd or Node-RED.
2. The product name, the logo and the domain must not contain a Mark.
3. The text says "compatible with Node-RED", and the README and the About text say that PNeX Flow is not affiliated with or endorsed by the OpenJS Foundation.
4. The PNeX Flow logo (`assets/logo.svg`) must not use parts of the Node-RED logo.
5. The repository must not contain code, texts, tests or icons of a product without an open source license. A translation is also not permitted (`connectors.md` §3.7).

## 5. Decisions

- **D3 Name PNeX Flow**: from the OpenJS trademark policy (2021-01-12): "A trademark must not be used as part of your product name". It gives as correct "<your product name> compatible with <the OpenJS Foundation mark>".
- **D51 Connectors with code of our own** (`connectors.md`).

## 6. Remaining work

- The packages have `LICENSE` and `NOTICE`, but no list of the licenses of the Rust crates in the programs.
- Legal check by a lawyer, if PNeX sells PNeX Flow, and before the first release with Connectors.
- A written license from the OpenJS Foundation is the only path to a name with "Node-RED".
