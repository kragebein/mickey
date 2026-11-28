//! Desktop-user plugin host. The elevated Windows input service never runs plugin code.
pub(crate) mod exchange;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

fn root() -> Result<PathBuf, String> {
    Ok(mickey_config::path()?.with_file_name("plugins"))
}

struct Package {
    name: String,
    version: String,
    settings: bool,
    program: PathBuf,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn read_package(dir: &Path, id: &str) -> Result<Package, String> {
    if !valid_id(id) {
        return Err("invalid plugin id".into());
    }
    let path = dir.join(id);
    let manifest: Value =
        serde_json::from_slice(&fs::read(path.join("plugin.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let field = |name: &str| {
        manifest[name]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("missing {name}"))
    };
    if manifest["api"].as_u64() != Some(1) || field("id")? != id {
        return Err("unsupported plugin API or mismatched directory name".into());
    }
    let program = path.join(format!("plugin{}", std::env::consts::EXE_SUFFIX));
    if !program.is_file() {
        return Err(format!("missing {}", program.display()));
    }
    Ok(Package {
        name: field("name")?.into(),
        version: field("version")?.into(),
        settings: manifest["settings"].as_bool().unwrap_or(false),
        program,
    })
}

fn installed(root: &Path) -> Result<BTreeMap<String, Result<Package, String>>, String> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut packages = BTreeMap::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.path().is_dir() {
            let id = entry.file_name().to_string_lossy().into_owned();
            packages.insert(id.clone(), read_package(root, &id));
        }
    }
    Ok(packages)
}

fn command(package: &Package, action: &str) -> Result<Command, String> {
    let mut cmd = Command::new(&package.program);
    cmd.arg(action)
        .env(
            "MICKEY_BIN",
            std::env::current_exe().map_err(|e| e.to_string())?,
        )
        .current_dir(package.program.parent().expect("package directory"));
    crate::platform::hide_console(&mut cmd);
    Ok(cmd)
}

fn marker(root: &Path, id: &str) -> PathBuf {
    root.with_file_name("enabled-plugins").join(id)
}

struct Running {
    child: Child,
    lines: SyncSender<String>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(package: &Package) -> Result<Running, String> {
    let mut child = command(package, "run")?
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut input = child.stdin.take().expect("piped stdin");
    let (lines, receive) = mpsc::sync_channel::<String>(32);
    crate::threads::spawn("plugin writer", move || {
        for line in receive {
            if writeln!(input, "{line}").is_err() {
                break;
            }
        }
    });
    let _ = lines.try_send(crate::control::EVENTS_READY.into());
    Ok(Running { child, lines })
}

fn host(root: &Path) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let lock = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.with_file_name("plugin-host.lock"))
        .map_err(|e| e.to_string())?;
    match lock.try_lock() {
        Ok(()) => (),
        Err(fs::TryLockError::WouldBlock) => return Ok(()),
        Err(e) => return Err(e.to_string()),
    }
    let (send, events) = mpsc::sync_channel(32);
    crate::threads::spawn("plugin events", move || {
        loop {
            if let Ok(lines) = crate::control::request("events") {
                for line in lines.map_while(Result::ok) {
                    if !line.starts_with('{') {
                        break;
                    }
                    if line != crate::control::EVENTS_READY && send.send(line).is_err() {
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    let mut children = HashMap::<String, Running>::new();
    let mut refresh = Instant::now();
    loop {
        if Instant::now() >= refresh {
            let packages = installed(root)?;
            children.retain(|id, r| {
                packages.get(id).is_some_and(Result::is_ok)
                    && marker(root, id).is_file()
                    && matches!(r.child.try_wait(), Ok(None))
            });
            for (id, package) in packages {
                if marker(root, &id).is_file()
                    && !children.contains_key(&id)
                    && let Ok(package) = package
                {
                    match start(&package) {
                        Ok(child) => {
                            children.insert(id, child);
                        }
                        Err(e) => eprintln!("mickey: starting plugin {id}: {e}"),
                    }
                }
            }
            refresh = Instant::now() + Duration::from_secs(1);
        }
        if let Ok(line) = events.recv_timeout(refresh.saturating_duration_since(Instant::now())) {
            children.retain(|id, r| {
                marker(root, id).is_file() && r.lines.try_send(line.clone()).is_ok()
            });
        }
    }
}

pub fn launch_host() -> Result<(), String> {
    if !crate::platform::desktop_user() {
        return Err(
            "Open Mickey settings from your desktop as a regular user to run plugins".into(),
        );
    }
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.args(["plugins", "host"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::platform::hide_console(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    crate::threads::spawn("plugin host", move || child.wait());
    Ok(())
}

pub fn run(action: &str, id: Option<&str>) -> Result<(), String> {
    if !crate::platform::desktop_user() {
        return Err("Open Mickey settings as a regular desktop user to manage plugins".into());
    }
    let root = root()?;
    if action == "list" {
        let rows = installed(&root)?.into_iter().map(|(id, pkg)| match pkg {
            Ok(p) => json!({"id":id,"name":p.name,"version":p.version,"settings":p.settings,"enabled":marker(&root,&id).is_file()}),
            Err(e) => json!({"id":id,"error":e})
        }).collect::<Vec<_>>();
        println!("{}", json!({"directory":root,"packages":rows}));
        return Ok(());
    }
    if action == "start" {
        return if root.with_file_name("enabled-plugins").is_dir() {
            launch_host()
        } else {
            Ok(())
        };
    }
    if action == "host" {
        return host(&root);
    }
    let id = id.filter(|id| valid_id(id)).ok_or("invalid plugin id")?;
    let enabled = marker(&root, id);
    if action == "disable" {
        return match fs::remove_file(enabled) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    let package = read_package(&root, id)?;
    match action {
        "enable" => {
            launch_host()?;
            fs::create_dir_all(enabled.parent().unwrap())
                .and_then(|()| fs::write(enabled, []))
                .map_err(|e| e.to_string())
        }
        "settings" if package.settings => {
            command(&package, "settings")?
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .stdin(Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        _ => Err("unsupported plugin action".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_checks_manifest_identity_version_and_program() {
        let root = std::env::temp_dir().join(format!("mickey-plugin-test-{}", std::process::id()));
        let pkg = root.join("example");
        fs::create_dir_all(&pkg).unwrap();
        let manifest =
            |api, id| json!({"api":api, "id":id, "version":"1", "name":"Example"}).to_string();
        for (api, id) in [(2, "example"), (1, "other")] {
            fs::write(pkg.join("plugin.json"), manifest(api, id)).unwrap();
            assert!(read_package(&root, "example").is_err());
        }
        fs::write(pkg.join("plugin.json"), manifest(1, "example")).unwrap();
        assert!(read_package(&root, "example").is_err());
        fs::write(
            pkg.join(format!("plugin{}", std::env::consts::EXE_SUFFIX)),
            [],
        )
        .unwrap();
        assert!(!read_package(&root, "example").unwrap().settings);
        assert!(read_package(&root, "../example").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
