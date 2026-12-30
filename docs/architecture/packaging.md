# Packaging

| Topic | Doc |
|---|---|
| Lexicon | `overview.md` §2 |
| The App | `ui.md` |
| Security of the web server | `overview.md` §3.7 |

## 1. Summary

PNeX Flow comes in three forms: the archive with the `pnex-flow` program, the Desktop application, and the Docker image. All three have the same runtime. The Desktop application and the image have the feature `full`, the App, the Editor and the Catalog. The light builds for embedded devices do not change.

## 2. Concepts

- **Desktop application**: the App of `ui/` as a native program for Windows, macOS and Linux (cargo feature `desktop`), with its own window and menu.
- **Runtime process**: the normal `pnex-flow` program, which the Desktop application starts.
- **Bundle**: a file that installs the Desktop application: `.exe` (NSIS), `.dmg`, `.deb` or `.AppImage`.
- **System web view**: the web component of the operating system: WebView2, WKWebView or WebKitGTK. It is not in the Bundle.
- **Image**: the Docker image `pnex-flow`.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    user[User] --> main[Main window: App]
    main -->|HTTP and /comms, from Rust| runtime[Runtime process]
    main -->|opens| second[Second window: Editor]
    second -->|HTTP on 127.0.0.1| runtime
    main -->|other links| browser[Browser of the system]
    second -->|other links| browser
    main -->|pipe| runtime
    runtime --> home[User directory]
```

## 3. Operation

### 3.1 Desktop application

At the start, the Desktop application reads the port in the configuration of the user directory, starts the Runtime process on `127.0.0.1`, and shows the App. It uses the same user directory as the command line: `PNEX_FLOW_HOME`, else `~/.pnex-flow`.

The components of the App run as native Rust code. The page in the main window has no address of the runtime, so all requests come from Rust and the runtime needs no CORS exception. The Editor needs the origin of the runtime. It opens in a second window at `http://127.0.0.1:<port>/?editor`.

| Menu | Effect |
|---|---|
| Flow editor | shows the main window |
| Node-RED editor | opens the second window |
| Data folder | opens the user directory |
| Open the log | opens `<userDir>/desktop/engine.log` |
| About PNeX Flow | version, license and trademark text |
| Quit | closes the windows and stops the Flows |

The language of the texts is the one of the system, English or French.

| File in `<userDir>/desktop/` | Content |
|---|---|
| `engine.log`, `engine.old.log` | log of this start and of the one before |
| `settings.json` | theme and login token of the App. On Linux and macOS, only the owner can read it |
| `app/`, `editor/` | data of the System web view |

```mermaid
---
config:
  layout: elk
---
stateDiagram-v2
    [*] --> Starting
    Starting --> Ready: the runtime answers
    Starting --> Failed: port in use, or the runtime ends
    Ready --> Failed: the runtime ends
    Failed --> Starting: Try again
    Ready --> Asks: Quit with undeployed changes
    Asks --> Ready: Stay
    Asks --> Stopping: Quit without deploying
    Ready --> Stopping: Quit
    Stopping --> [*]: the Flows stopped
```

**Stop.** The Desktop application holds the standard input of the Runtime process (`run --stop-with-stdin`). When it ends, also by a crash, the pipe closes and the Flows stop. After 10 s, the Runtime process ends in all cases.

**Two instances.** With `--stop-with-stdin`, the runtime locks `<userDir>/.pnex-flow.lock` for itself. A command line instance takes a shared lock. Thus the Desktop application and another instance cannot write the same Flows. Two command line instances can share a user directory, as before.

**Port.** The port comes from `bind`, else from `[ui-host] port`, else it is 1888. If another program uses it, the Desktop application says so and does not take another port. An OAuth2 login needs a port that does not change.

**Links.** A link that is not of the runtime opens in the browser of the system. This includes the page of an OAuth2 login. That page comes back to `http://127.0.0.1:<port>/connectors/oauth2/callback`, and the Account then shows its state. A download goes to the download folder.

**Not supported.** The Desktop application shows an error for `web.https` and for `web.httpAdminRoot = false`.

### 3.2 Install the Desktop application

| System | Bundle | It needs |
|---|---|---|
| Windows 10 and 11, x86_64 | `PNeX Flow_<version>_x64-setup.exe`, for one user | WebView2. The installer gets it when it is missing |
| macOS 11 or later, arm64 and x86_64 | `PNeX Flow_<version>_<arch>.dmg`, not in the releases: build it on a Mac (§3.3) | nothing |
| Ubuntu 24.04, Debian 13 or later, x86_64 | `pnex-flow-ui_<version>_amd64.deb` | the packages that `apt` installs |
| Linux with glibc 2.39 or later, x86_64 | `pnex-flow-ui_<version>_x86_64.AppImage` | `webkit2gtk-4.1`, GTK 3 and `fusermount3` of the system |

**Danger:** On Windows, install in a folder that has no other files. The uninstaller deletes the full folder.

A Bundle without the signature of a publisher gives a warning at the first start. On Windows, select **More info**, then **Run anyway**. On macOS:

1. Move `PNeX Flow.app` to `/Applications`.
2. Run `xattr -dr com.apple.quarantine "/Applications/PNeX Flow.app"`.

The version of a Bundle has no `-beta.N`. The About text has the full version.

### 3.3 Build the Desktop application

1. Install the build tools of `README.md`, `bun`, and `dioxus-cli` 0.8.0-alpha.4.
2. On Linux, install the development files of `webkit2gtk-4.1`, GTK 3, D-Bus and OpenSSL.
3. Run `task desktop`. The Bundles are in `ui/dist/desktop/`.

`scripts/stage-package.py` puts the runtime, its web files, the Catalog, `LICENSE` and `NOTICE` in `ui/engine/`. `dx bundle` adds this directory as a resource. `scripts/slim-appimage.sh` removes the system libraries from the AppImage: WebKitGTK starts helper programs from a fixed path, so its library must come from the same system.

`ui/Cargo.toml` has the version of the root `Cargo.toml` without `-beta.N`. `scripts/check-release-version.py` checks it for a tag.

### 3.4 Docker image

```bash
docker run -d --name pnex-flow --restart unless-stopped \
  -p 127.0.0.1:1888:1888 -v pnex-flow:/data shanisma/pnex-flow:<version>
```

**Danger:** In the container, the runtime listens on all addresses. Without `adminAuth`, each person who can open the port can change the Flows and run programs in the container. Set `adminAuth` (`overview.md` §3.7) before you publish the port on another address than `127.0.0.1`.

`compose.yaml`:

```yaml
services:
  pnex-flow:
    image: shanisma/pnex-flow:<version>
    restart: unless-stopped
    ports: ["127.0.0.1:1888:1888"]
    volumes: ["pnex-flow:/data"]
    read_only: true
    tmpfs: [/tmp]
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
volumes:
  pnex-flow:
```

- The user directory is `/data`. The configuration file is `/data/pnex-flow.toml`.
- The user is `pnex`, with the id 1000. If you mount a directory of the host, this id must be able to write in it.
- The root file system can be read-only.
- The health check needs an HTTP answer on port 1888. With `web.https` or another port, give your own `--health-cmd`.
- `docker stop` sends SIGTERM, and the Flows stop.
- To install a Connector of the Catalog, copy its Manifest from `/opt/pnex-flow/shared/connectors` to `/data/connectors`.
- The image does not have `git`, which the Projects need.

`task docker` builds the image `pnex-flow` for the processor of the computer. `scripts/smoke-docker.sh pnex-flow` tests it.

### 3.5 CI

`.github/workflows/packages.yml` builds the Bundles and the Image on a runner of each system and processor. It starts each one, stops it, and checks that no Runtime process stays (`scripts/smoke-desktop.py`, `scripts/smoke-docker.sh`).

The workflow does not build the macOS Bundles. GitHub often gives no macOS machine, and the publication waits for all the Bundles. The steps for macOS stay in the workflow: to use them again, add the two macOS lines to its matrix.

| Event | Result |
|---|---|
| push to `dev-*`, or a manual run | the files are artifacts of the run. Nothing is published |
| tag `v*` | the Bundles are in the GitHub release, and the Image is on Docker Hub (`shanisma/pnex-flow`) |

| Secret | Use |
|---|---|
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD` | signature on macOS (`.p12` in base64) |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | notarization on macOS |
| `WINDOWS_CERTIFICATE`, `WINDOWS_CERTIFICATE_PASSWORD` | signature on Windows (`.pfx` in base64) |

Without a secret, the Bundle has no signature of a publisher, and the run says it.

## 4. Requirements

1. The Desktop application must listen on `127.0.0.1` only.
2. After the end of the Desktop application, no Runtime process must stay, also after a crash.
3. The pages must not get access to the files or to the programs of the computer. The Editor window can send only `dirty`, `clean`, `close`, and `open` with a web address.
4. The dependencies of the feature `desktop` must not go into the web build of the App or into the root `Cargo.lock`.
5. A start error must show its cause and the path of the log.
6. The Image must not run as root.
7. A run without a `v*` tag must not publish.

## 5. Decisions

- **D60 The Desktop application is the App with Dioxus desktop**: one UI crate for the web and the desktop, as in pnex-rust. No Electron, no browser in the Bundle.
- **D61 The runtime of the Desktop application is a child process**: it is the same program as on the command line. Its dependencies stay out of `ui/`, and a crash does not close the window.
- **D62 One writer for a user directory with the Desktop application**: `--stop-with-stdin` takes the user directory for itself (`.pnex-flow.lock`).
- **D63 The Image is Debian slim with a user that is not root**: the `exec` Node needs a shell.
- **D64 The Image is on Docker Hub, as `shanisma/pnex-flow`**: the Images of pnex-rust are there too. The secrets `DOCKER_USERNAME` and `DOCKER_TOKEN` of the repository give the access.

## 6. Interfaces

| File | Content |
|---|---|
| `ui/src/desktop.rs` | windows, menu, life of the Desktop application |
| `ui/src/engine.rs` | start and stop of the Runtime process |
| `ui/src/native.rs` | settings, language, dates and links without a browser |
| `ui/Dioxus.toml` | `[bundle]`: name, icons, resources, packages |
| `src/runner.rs` | `--stop-with-stdin` and the lock of the user directory |
| `Dockerfile`, `.dockerignore` | the Image |

## 7. Remaining work

- Build the macOS Bundles in CI again when GitHub gives macOS machines. Then start the arm64 Bundle on an Apple Silicon computer.
- Choice of the user: certificates for the signatures of Windows and macOS.
- Choice of the user: a Desktop application for Linux on arm64.
- Two copies of the Desktop application: the second one shows an error. It does not show the window of the first one.
