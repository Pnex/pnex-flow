//! Python bindings for the storage (`runtime/lib/storage`), so the pytest suite can port the
//! specs of `storage/index.js`, `localfilesystem/*` and `localfilesystem/projects/*`, which drive
//! these parts directly.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use pnex_flow_core::runtime::settings::Settings;
use pnex_flow_core::runtime::storage::localfilesystem::LocalFileSystem;
use pnex_flow_core::runtime::storage::projects::auth::{self, Auth, AuthCache, ResponseServer};
use pnex_flow_core::runtime::storage::projects::git::Git;
use pnex_flow_core::runtime::storage::projects::project::{FileSetProject, Project, default_file};
use pnex_flow_core::runtime::storage::projects::ssh::{KeyOptions, Keygen, Ssh};
use pnex_flow_core::runtime::storage::projects::{Tools, load};
use pnex_flow_core::runtime::storage::{SResult, Storage, StorageError, StorageModule, util};
use pyo3::exceptions::PyException;
use pyo3::prelude::*;
use serde_json::{Map, Value, json};

use crate::json::{json_value_to_py_object, py_object_to_json_value};

pyo3::create_exception!(pnex_flow_pymod, PyStorageError, PyException);

/// A `StorageError` as a Python exception with `code`, `message` and `remote`.
fn to_py_err(e: StorageError) -> PyErr {
    Python::attach(|py| {
        let err = PyStorageError::new_err(e.message.clone());
        let value = err.value(py);
        let _ = value.setattr("code", e.code.clone());
        let _ = value.setattr("message", e.message.clone());
        let _ = value.setattr("remote", e.remote.clone());
        err
    })
}

fn py_value(py: Python, value: &Value) -> PyResult<Py<PyAny>> {
    json_value_to_py_object(py, value)
}

fn res<T>(r: SResult<T>) -> PyResult<T> {
    r.map_err(to_py_err)
}

fn opt(py: Python, value: Option<SResult<Value>>) -> PyResult<Py<PyAny>> {
    match value {
        Some(v) => py_value(py, &res(v)?),
        None => Ok(py.None()),
    }
}

fn settings_of(obj: &Bound<'_, PyAny>) -> PyResult<Arc<Settings>> {
    match py_object_to_json_value(obj)? {
        Value::Object(map) => Ok(Arc::new(Settings::new(map))),
        _ => Err(PyException::new_err("the settings must be a dict")),
    }
}

/// The `localfilesystem` storage module. `git` and `keygen` name other programs (test doubles).
#[pyclass(name = "LocalFileSystem", module = "pnex_flow_pymod")]
pub struct PyLocalFileSystem {
    inner: Arc<LocalFileSystem>,
}

#[pymethods]
impl PyLocalFileSystem {
    #[new]
    #[pyo3(signature = (settings, git=None, keygen=None))]
    fn new(settings: &Bound<'_, PyAny>, git: Option<String>, keygen: Option<String>) -> PyResult<Self> {
        let mut module = LocalFileSystem::new(settings_of(settings)?);
        if git.is_some() || keygen.is_some() {
            module = module.with_programs(
                git.map(Git::with_command).unwrap_or_default(),
                keygen.map(Keygen::with_command).unwrap_or_default(),
            );
        }
        Ok(PyLocalFileSystem { inner: Arc::new(module) })
    }

    fn init(&self, py: Python) -> PyResult<()> {
        let inner = self.inner.clone();
        py.detach(move || inner.init()).map_err(to_py_err)
    }

    fn user_dir(&self) -> Option<String> {
        self.inner.user_dir().map(|d| d.to_string_lossy().into_owned())
    }

    fn get_flows(&self, py: Python) -> PyResult<Py<PyAny>> {
        py_value(py, &res(self.inner.get_flows())?)
    }

    #[pyo3(signature = (flows, user=None))]
    fn save_flows(&self, flows: &Bound<'_, PyAny>, user: Option<String>) -> PyResult<()> {
        res(self.inner.save_flows(&py_object_to_json_value(flows)?, user.as_deref()))
    }

    fn get_credentials(&self, py: Python) -> PyResult<Py<PyAny>> {
        py_value(py, &res(self.inner.get_credentials())?)
    }

    fn save_credentials(&self, credentials: &Bound<'_, PyAny>) -> PyResult<()> {
        res(self.inner.save_credentials(&py_object_to_json_value(credentials)?))
    }

    fn get_settings(&self, py: Python) -> PyResult<Py<PyAny>> {
        opt(py, self.inner.get_settings())
    }

    fn save_settings(&self, settings: &Bound<'_, PyAny>) -> PyResult<()> {
        self.inner.save_settings(&py_object_to_json_value(settings)?).map(res).transpose().map(|_| ())
    }

    fn get_sessions(&self, py: Python) -> PyResult<Py<PyAny>> {
        opt(py, self.inner.get_sessions())
    }

    fn save_sessions(&self, sessions: &Bound<'_, PyAny>) -> PyResult<()> {
        self.inner.save_sessions(&py_object_to_json_value(sessions)?).map(res).transpose().map(|_| ())
    }

    fn get_library_entry(&self, py: Python, kind: &str, path: &str) -> PyResult<Py<PyAny>> {
        py_value(py, &res(self.inner.get_library_entry(kind, path))?)
    }

    fn save_library_entry(&self, kind: &str, path: &str, meta: &Bound<'_, PyAny>, body: &str) -> PyResult<()> {
        let meta = py_object_to_json_value(meta)?.as_object().cloned().unwrap_or_default();
        res(self.inner.save_library_entry(kind, path, &meta, body))
    }
}

/// A storage module written in Python: an object with the methods of the module interface
/// (`init`, `get_flows`, ...). An optional method that is missing is `None` to the storage.
struct PyModule(Py<PyAny>);

impl PyModule {
    fn call(&self, name: &str, args: Vec<Value>) -> Option<SResult<Value>> {
        Python::attach(|py| {
            let obj = self.0.bind(py);
            if !obj.hasattr(name).unwrap_or(false) {
                return None;
            }
            let args: Vec<Py<PyAny>> = match args.iter().map(|a| json_value_to_py_object(py, a)).collect() {
                Ok(args) => args,
                Err(e) => return Some(Err(StorageError::new(e.to_string()))),
            };
            let args = match pyo3::types::PyTuple::new(py, args) {
                Ok(args) => args,
                Err(e) => return Some(Err(StorageError::new(e.to_string()))),
            };
            Some(
                obj.call_method1(name, args)
                    .and_then(|r| py_object_to_json_value(&r))
                    .map_err(|e| StorageError::new(e.to_string())),
            )
        })
    }

    fn required(&self, name: &str, args: Vec<Value>) -> SResult<Value> {
        self.call(name, args)
            .unwrap_or_else(|| Err(StorageError::new(format!("storageModule.{name} is not a function"))))
    }
}

impl StorageModule for PyModule {
    fn init(&self) -> SResult<()> {
        self.required("init", vec![json!({})]).map(|_| ())
    }
    fn get_flows(&self) -> SResult<Value> {
        self.required("get_flows", vec![])
    }
    fn save_flows(&self, flows: &Value, user: Option<&str>) -> SResult<()> {
        self.required("save_flows", vec![flows.clone(), json!(user)]).map(|_| ())
    }
    fn get_credentials(&self) -> SResult<Value> {
        self.required("get_credentials", vec![])
    }
    fn save_credentials(&self, credentials: &Value) -> SResult<()> {
        self.required("save_credentials", vec![credentials.clone()]).map(|_| ())
    }
    fn get_settings(&self) -> Option<SResult<Value>> {
        self.call("get_settings", vec![])
    }
    fn save_settings(&self, settings: &Value) -> Option<SResult<()>> {
        self.call("save_settings", vec![settings.clone()]).map(|r| r.map(|_| ()))
    }
    fn get_sessions(&self) -> Option<SResult<Value>> {
        self.call("get_sessions", vec![])
    }
    fn save_sessions(&self, sessions: &Value) -> Option<SResult<()>> {
        self.call("save_sessions", vec![sessions.clone()]).map(|r| r.map(|_| ()))
    }
    fn get_library_entry(&self, kind: &str, path: &str) -> SResult<Value> {
        self.required("get_library_entry", vec![json!(kind), json!(path)])
    }
    fn save_library_entry(&self, kind: &str, path: &str, meta: &Map<String, Value>, body: &str) -> SResult<()> {
        self.required("save_library_entry", vec![json!(kind), json!(path), Value::Object(meta.clone()), json!(body)])
            .map(|_| ())
    }
    fn get_all_flows(&self) -> Option<SResult<Value>> {
        self.call("get_all_flows", vec![])
    }
    fn get_flow(&self, name: &str) -> Option<SResult<Value>> {
        self.call("get_flow", vec![json!(name)])
    }
    fn save_flow(&self, name: &str, data: &str) -> Option<SResult<()>> {
        self.call("save_flow", vec![json!(name), json!(data)]).map(|r| r.map(|_| ()))
    }
}

/// Upstream `storage/index.js`: the storage with a module.
#[pyclass(name = "Storage", module = "pnex_flow_pymod")]
pub struct PyStorage {
    inner: Arc<Storage>,
}

#[pymethods]
impl PyStorage {
    /// The storage with a module: a `LocalFileSystem`, or a Python object (a custom module).
    #[new]
    fn new(py: Python, module: &Bound<'_, PyAny>) -> PyResult<Self> {
        let module: Arc<dyn StorageModule> = match module.cast::<PyLocalFileSystem>() {
            Ok(local) => local.borrow().inner.clone(),
            Err(_) => Arc::new(PyModule(module.clone().unbind())),
        };
        let storage = py.detach(move || Storage::init(module)).map_err(to_py_err)?;
        Ok(PyStorage { inner: Arc::new(storage) })
    }

    /// Upstream `moduleSelector` with `settings.storageModule`.
    #[staticmethod]
    fn select(settings: &Bound<'_, PyAny>, name: Option<String>) -> PyResult<()> {
        res(Storage::select(name.as_deref(), settings_of(settings)?).map(|_| ()))
    }

    fn get_flows(&self, py: Python) -> PyResult<Py<PyAny>> {
        let config = res(self.inner.get_flows())?;
        py_value(py, &json!({"flows": config.flows, "credentials": config.credentials, "rev": config.rev}))
    }

    #[pyo3(signature = (config, user=None))]
    fn save_flows(&self, config: &Bound<'_, PyAny>, user: Option<String>) -> PyResult<String> {
        let config = py_object_to_json_value(config)?;
        let credentials = config.get("credentials").filter(|_| config.get("credentialsDirty") == Some(&json!(true)));
        res(self.inner.save_flows(&config["flows"], credentials, user.as_deref()))
    }

    fn get_settings(&self, py: Python) -> PyResult<Py<PyAny>> {
        py_value(py, &res(self.inner.get_settings())?.unwrap_or(Value::Null))
    }

    fn save_settings(&self, settings: &Bound<'_, PyAny>) -> PyResult<()> {
        res(self.inner.save_settings(&py_object_to_json_value(settings)?))
    }

    fn get_sessions(&self, py: Python) -> PyResult<Py<PyAny>> {
        py_value(py, &res(self.inner.get_sessions())?.unwrap_or(Value::Null))
    }

    fn save_sessions(&self, sessions: &Bound<'_, PyAny>) -> PyResult<()> {
        res(self.inner.save_sessions(&py_object_to_json_value(sessions)?))
    }

    fn get_library_entry(&self, py: Python, kind: &str, path: &str) -> PyResult<Py<PyAny>> {
        py_value(py, &res(self.inner.get_library_entry(kind, path))?)
    }

    fn save_library_entry(&self, kind: &str, path: &str, meta: &Bound<'_, PyAny>, body: &str) -> PyResult<()> {
        let meta = py_object_to_json_value(meta)?.as_object().cloned().unwrap_or_default();
        res(self.inner.save_library_entry(kind, path, &meta, body))
    }

    fn get_all_flows(&self, py: Python) -> PyResult<Py<PyAny>> {
        py_value(py, &res(self.inner.get_all_flows())?)
    }

    fn get_flow(&self, py: Python, name: &str) -> PyResult<Py<PyAny>> {
        py_value(py, &res(self.inner.get_flow(name))?)
    }

    fn save_flow(&self, name: &str, data: &str) -> PyResult<()> {
        res(self.inner.save_flow(name, data))
    }
}

/// `util.writeFile`, run by several threads at once on the same file when `copies` > 1.
#[pyfunction]
#[pyo3(signature = (path, content, backup=None))]
pub fn storage_write_file(py: Python, path: PathBuf, content: String, backup: Option<PathBuf>) -> PyResult<()> {
    py.detach(move || util::write_file(&path, &content, backup.as_deref()))
        .map_err(|e| to_py_err(StorageError::from(e)))
}

/// Write the same file from several threads: each writes its own content.
#[pyfunction]
pub fn storage_write_file_concurrently(py: Python, path: PathBuf, contents: Vec<String>) -> PyResult<()> {
    py.detach(move || {
        let handles: Vec<_> = contents
            .into_iter()
            .map(|content| {
                let path = path.clone();
                std::thread::spawn(move || util::write_file(&path, &content, None))
            })
            .collect();
        handles.into_iter().try_for_each(|h| h.join().unwrap_or_else(|_| Err(std::io::Error::other("panic"))))
    })
    .map_err(|e| to_py_err(StorageError::from(e)))
}

/// `util.parseJSON`.
#[pyfunction]
pub fn storage_parse_json(py: Python, text: &str) -> PyResult<Py<PyAny>> {
    let value = util::parse_json(text).map_err(|e| to_py_err(e.into()))?;
    py_value(py, &value)
}

/// The number of `fsync` calls of the storage, and whether they fail (a test fault).
#[pyfunction]
#[pyo3(signature = (fail=None))]
pub fn storage_fsync(fail: Option<bool>) -> usize {
    if let Some(fail) = fail {
        util::FAIL_FSYNC.store(fail, Ordering::SeqCst);
    }
    util::FSYNC_CALLS.load(Ordering::SeqCst)
}

/// `defaultFileSet[file](project)`.
#[pyfunction]
#[pyo3(signature = (file, name, summary=None, flow=None, credentials=None))]
pub fn storage_default_file(
    file: &str,
    name: &str,
    summary: Option<String>,
    flow: Option<String>,
    credentials: Option<String>,
) -> String {
    default_file(file, &FileSetProject { name: name.to_owned(), summary, flow, credentials })
}

/// `ssh-keygen` (upstream `keygen.js`).
#[pyfunction]
#[pyo3(signature = (command, location=None, comment=None, password=None, size=None))]
pub fn storage_generate_key(
    py: Python,
    command: String,
    location: Option<PathBuf>,
    comment: Option<String>,
    password: Option<String>,
    size: Option<i64>,
) -> PyResult<String> {
    let options = KeyOptions { location, comment, password, size };
    py.detach(move || Keygen::with_command(command).generate_key(&options)).map_err(to_py_err)
}

/// The SSH keys of the users (upstream `ssh/index.js`).
#[pyclass(name = "SshKeys", module = "pnex_flow_pymod")]
pub struct PySsh {
    inner: Ssh,
}

#[pymethods]
impl PySsh {
    #[new]
    #[pyo3(signature = (user_dir, keygen=None))]
    fn new(user_dir: PathBuf, keygen: Option<String>) -> PyResult<Self> {
        let keygen = keygen.map(Keygen::with_command).unwrap_or_default();
        Ok(PySsh { inner: res(Ssh::init(&user_dir, keygen))? })
    }

    fn list_ssh_keys(&self, py: Python, username: &str) -> PyResult<Py<PyAny>> {
        py_value(py, &Value::Array(res(self.inner.list_ssh_keys(username))?))
    }

    fn get_ssh_key(&self, username: &str, name: &str) -> PyResult<Option<String>> {
        res(self.inner.get_ssh_key(username, name))
    }

    fn generate_ssh_key(&self, py: Python, username: &str, options: &Bound<'_, PyAny>) -> PyResult<String> {
        let options = py_object_to_json_value(options)?;
        py.detach(|| self.inner.generate_ssh_key(username, &options)).map_err(to_py_err)
    }

    fn delete_ssh_key(&self, username: &str, name: &str) -> PyResult<()> {
        res(self.inner.delete_ssh_key(username, name))
    }

    fn get_private_key_path(&self, username: &str, name: &str) -> Option<PathBuf> {
        self.inner.get_private_key_path(username, name)
    }
}

fn auth_value(auth: Option<Auth>) -> Value {
    match auth {
        Some(a) => {
            json!({"username": a.username, "password": a.password, "key_path": a.key_path, "passphrase": a.passphrase})
        }
        None => Value::Null,
    }
}

/// Upstream `git/authCache.js`.
#[pyclass(name = "AuthCache", module = "pnex_flow_pymod")]
#[derive(Default)]
pub struct PyAuthCache {
    inner: AuthCache,
}

#[pymethods]
impl PyAuthCache {
    #[new]
    fn new() -> Self {
        Self::default()
    }

    fn set(&self, project: &str, remote: &str, user: &str, auth: &Bound<'_, PyAny>) -> PyResult<()> {
        self.inner.set(project, remote, user, Auth::from_value(&py_object_to_json_value(auth)?));
        Ok(())
    }

    fn get(&self, py: Python, project: &str, remote: &str, user: &str) -> PyResult<Py<PyAny>> {
        py_value(py, &auth_value(self.inner.get(project, remote, user)))
    }

    #[pyo3(signature = (project, remote=None, user=None))]
    fn clear(&self, project: &str, remote: Option<String>, user: Option<String>) {
        self.inner.clear(project, remote.as_deref(), user.as_deref());
    }
}

/// Upstream `git/authServer.js`: the socket that answers the prompts of `askpass`.
#[pyclass(name = "ResponseServer", module = "pnex_flow_pymod")]
pub struct PyResponseServer {
    inner: Option<ResponseServer>,
}

#[pymethods]
impl PyResponseServer {
    #[new]
    fn new(auth: &Bound<'_, PyAny>) -> PyResult<Self> {
        let auth = Auth::from_value(&py_object_to_json_value(auth)?);
        Ok(PyResponseServer { inner: Some(res(ResponseServer::start(auth))?) })
    }

    fn path(&self) -> Option<String> {
        self.inner.as_ref().map(|s| s.path().to_string_lossy().into_owned())
    }

    fn env(&self) -> Vec<(String, String)> {
        self.inner.as_ref().map(ResponseServer::env).unwrap_or_default()
    }

    fn close(&mut self) {
        if let Some(server) = self.inner.take() {
            server.close();
        }
    }
}

/// Upstream `git/authWriter.js`: send a prompt to the socket and return the answer.
#[pyfunction]
pub fn storage_askpass(py: Python, sock: PathBuf, prompt: String) -> PyResult<String> {
    py.detach(move || auth::write_prompt(&sock, &prompt)).map_err(to_py_err)
}

/// Upstream `git/index.js`, with another program as `git` (a test double) when given.
#[pyclass(name = "Git", module = "pnex_flow_pymod")]
pub struct PyGit {
    inner: Git,
}

#[pymethods]
impl PyGit {
    #[new]
    #[pyo3(signature = (command=None))]
    fn new(command: Option<String>) -> Self {
        PyGit { inner: command.map(Git::with_command).unwrap_or_default() }
    }

    fn is_unmerged(&self, py: Python, cwd: PathBuf, file: String) -> PyResult<bool> {
        py.detach(|| self.inner.is_unmerged(&cwd, &file)).map_err(to_py_err)
    }

    fn get_file(&self, py: Python, cwd: PathBuf, file: String, treeish: String) -> PyResult<String> {
        py.detach(|| self.inner.get_file(&cwd, &file, &treeish)).map_err(to_py_err)
    }

    fn get_remotes(&self, py: Python, cwd: PathBuf) -> PyResult<Py<PyAny>> {
        let remotes = py.detach(|| self.inner.get_remotes(&cwd)).map_err(to_py_err)?;
        py_value(py, &json!(remotes))
    }

    fn add_remote(&self, py: Python, cwd: PathBuf, name: String, url: String) -> PyResult<String> {
        py.detach(|| self.inner.add_remote(&cwd, &name, &url)).map_err(to_py_err)
    }

    #[pyo3(signature = (cwd, limit=None, before=None))]
    fn get_commits(
        &self,
        py: Python,
        cwd: PathBuf,
        limit: Option<&Bound<'_, PyAny>>,
        before: Option<String>,
    ) -> PyResult<Py<PyAny>> {
        let limit = limit.map(py_object_to_json_value).transpose()?;
        let result =
            py.detach(|| self.inner.get_commits(&cwd, limit.as_ref(), before.as_deref())).map_err(to_py_err)?;
        py_value(py, &result)
    }
}

/// Upstream `Project.js`: a project in a directory. The settings hold `userDir` and `settings`.
#[pyclass(name = "Project", module = "pnex_flow_pymod")]
pub struct PyProject {
    inner: Project,
}

#[pymethods]
impl PyProject {
    #[staticmethod]
    #[pyo3(signature = (user_dir, path, settings=None))]
    fn load(py: Python, user_dir: PathBuf, path: PathBuf, settings: Option<&Bound<'_, PyAny>>) -> PyResult<Self> {
        let settings = settings.map(py_object_to_json_value).transpose()?;
        let mut settings = settings.and_then(|s| s.as_object().cloned()).unwrap_or_default();
        settings.insert("userDir".to_owned(), json!(user_dir));
        let settings = Arc::new(Settings::new(settings));
        let tools = Tools::new(settings, Git::default(), None);
        Ok(PyProject { inner: py.detach(|| load(&tools, &user_dir.join("projects"), &path)).map_err(to_py_err)? })
    }

    fn name(&self) -> String {
        self.inner.name.clone()
    }

    fn check_file(&self, file: PathBuf) -> PyResult<PathBuf> {
        self.inner.check_file(&file).map_err(to_py_err)
    }

    fn get_file(&self, file: &str, treeish: &str) -> PyResult<String> {
        self.inner.get_file(file, treeish).map_err(to_py_err)
    }

    fn initialise(&mut self, data: &Bound<'_, PyAny>) -> PyResult<()> {
        self.inner.initialise(None, &py_object_to_json_value(data)?).map_err(to_py_err)
    }

    fn update(&mut self, data: &Bound<'_, PyAny>) -> PyResult<()> {
        self.inner.update(None, &py_object_to_json_value(data)?).map(|_| ()).map_err(to_py_err)
    }

    fn export(&self, py: Python) -> PyResult<Py<PyAny>> {
        py_value(py, &self.inner.export())
    }

    fn flow_file(&self) -> Option<PathBuf> {
        self.inner.flow_file()
    }

    fn credentials_file(&self) -> Option<PathBuf> {
        self.inner.credentials_file()
    }

    fn resolve_merge(&mut self, py: Python, file: String, resolution: &Bound<'_, PyAny>) -> PyResult<()> {
        let resolution = py_object_to_json_value(resolution)?;
        let inner = &mut self.inner;
        py.detach(|| inner.resolve_merge(&file, &resolution)).map_err(to_py_err)
    }

    fn status(&mut self, py: Python) -> PyResult<Py<PyAny>> {
        let inner = &mut self.inner;
        let status = py.detach(|| inner.status(None, false)).map_err(to_py_err)?;
        py_value(py, &status)
    }
}

pub fn register(m: &Bound<'_, pyo3::types::PyModule>) -> PyResult<()> {
    m.add("StorageError", m.py().get_type::<PyStorageError>())?;
    m.add_class::<PyLocalFileSystem>()?;
    m.add_class::<PyStorage>()?;
    m.add_class::<PySsh>()?;
    m.add_class::<PyAuthCache>()?;
    m.add_class::<PyResponseServer>()?;
    m.add_class::<PyGit>()?;
    m.add_class::<PyProject>()?;
    m.add_function(wrap_pyfunction!(storage_write_file, m)?)?;
    m.add_function(wrap_pyfunction!(storage_write_file_concurrently, m)?)?;
    m.add_function(wrap_pyfunction!(storage_parse_json, m)?)?;
    m.add_function(wrap_pyfunction!(storage_fsync, m)?)?;
    m.add_function(wrap_pyfunction!(storage_default_file, m)?)?;
    m.add_function(wrap_pyfunction!(storage_generate_key, m)?)?;
    m.add_function(wrap_pyfunction!(storage_askpass, m)?)?;
    Ok(())
}
