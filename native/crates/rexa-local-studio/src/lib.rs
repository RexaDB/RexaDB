//! Local workspace lifecycle. Each instance owns a loopback port and a SQLite database.
mod api;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tokio::{net::TcpListener, task::JoinHandle};

#[derive(Clone, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    port: u16,
    enabled: bool,
}
impl Server {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
    fn save(&self, dir: &Path) -> Result<()> {
        let temp = dir.join("server.tmp");
        fs::write(&temp, serde_json::to_vec(self)?)?;
        fs::rename(temp, dir.join("server.json"))?;
        Ok(())
    }
}
struct Instance {
    dir: PathBuf,
    server: Server,
    task: Option<JoinHandle<()>>,
}
impl Drop for Instance {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}
impl Instance {
    fn running(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.is_finished())
    }
    fn serve(&mut self, listener: TcpListener, state: api::ApiState) {
        let app = api::router(state);
        self.task = Some(tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                log::error!("Workspace stopped: {e}");
            }
        }));
    }
    async fn start(&mut self) -> Result<()> {
        if self.running() {
            return Ok(());
        }
        let listener = TcpListener::bind(("127.0.0.1", self.server.port))
            .await
            .context("Workspace port unavailable")?;
        let path = self.dir.join("studio.db");
        ensure!(path.is_file(), "Missing workspace database");
        let state = api::open(&path, self.server.name.clone())?;
        self.server.enabled = true;
        self.server.save(&self.dir)?;
        self.serve(listener, state);
        Ok(())
    }
}

pub struct Session {
    pub name: String,
    pub url: String,
    pub user: String,
    pub token: String,
}

#[derive(Default)]
pub struct Manager {
    instances: tokio::sync::Mutex<Vec<Instance>>,
    // GPUI reads this without waiting for a server operation or password hash.
    status: Mutex<Vec<(Server, bool)>>,
}
impl Manager {
    pub fn list(&self) -> Vec<(Server, bool)> {
        self.status.lock().unwrap().clone()
    }
    fn publish(&self, instances: &[Instance]) {
        *self.status.lock().unwrap() = instances
            .iter()
            .map(|i| (i.server.clone(), i.running()))
            .collect();
    }

    pub async fn restore(&self, root: &Path) -> Result<()> {
        let mut instances = self.instances.lock().await;
        if !root.exists() {
            return Ok(());
        }
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let dir = entry.path();
            let config = dir.join("server.json");
            if !entry.file_type()?.is_dir()
                || !config.is_file()
                || instances.iter().any(|i| i.dir == dir)
            {
                continue;
            }
            let server: Server = match serde_json::from_slice(&fs::read(config)?) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("Invalid workspace metadata: {e}");
                    continue;
                }
            };
            let mut instance = Instance {
                dir,
                server,
                task: None,
            };
            if instance.server.enabled {
                if let Err(e) = instance.start().await {
                    log::warn!("Workspace startup failed: {e}");
                }
            }
            instances.push(instance);
        }
        self.publish(&instances);
        Ok(())
    }

    pub async fn create(
        &self,
        root: &Path,
        name: String,
        email: String,
        password: String,
    ) -> Result<Session> {
        let name = name.trim().to_owned();
        let email = email.trim().to_lowercase();
        ensure!(
            !name.is_empty() && name.chars().count() <= 100,
            "Enter a workspace name of up to 100 characters."
        );
        ensure!(
            email.split_once('@').is_some_and(|(a, b)| !a.is_empty()
                && b.contains('.')
                && !b.contains('@')
                && !b.starts_with('.')
                && !b.ends_with('.'))
                && !email.contains(char::is_whitespace),
            "Enter a valid admin email."
        );
        ensure!(
            password.chars().count() >= 8 && password.len() <= 72,
            "Use at least 8 characters and at most 72 bytes for the password."
        );
        let mut instances = self.instances.lock().await;
        ensure!(
            !instances
                .iter()
                .any(|i| i.server.name.to_lowercase() == name.to_lowercase()),
            "A local workspace already has this name."
        );
        fs::create_dir_all(root)?;
        let listener = loop {
            let l = TcpListener::bind(("127.0.0.1", 0)).await?;
            let port = l.local_addr()?.port();
            if !instances.iter().any(|i| i.server.port == port) {
                break l;
            }
        };
        let server = Server {
            name: name.clone(),
            port: listener.local_addr()?.port(),
            enabled: true,
        };
        let dir = root.join(api::uuid_like());
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
        let path = dir.join("studio.db");
        let label = name.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<_> {
            let state = api::open(&path, label)?;
            let (user, token) = api::provision(&state, &email, password)?;
            Ok((state, user, token))
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r)
        .and_then(|v| {
            server.save(&dir)?;
            Ok(v)
        });
        let (state, user, token) = match result {
            Ok(v) => v,
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        let url = server.url();
        let mut instance = Instance {
            dir,
            server,
            task: None,
        };
        instance.serve(listener, state);
        instances.push(instance);
        self.publish(&instances);
        Ok(Session {
            name,
            url,
            user,
            token,
        })
    }

    pub async fn set_running(&self, url: &str, running: bool) -> Result<()> {
        let mut instances = self.instances.lock().await;
        let instance = instances
            .iter_mut()
            .find(|i| i.server.url() == url)
            .context("Unknown local workspace")?;
        if running {
            instance.start().await?;
        } else {
            instance.server.enabled = false;
            instance.server.save(&instance.dir)?;
            if let Some(t) = instance.task.take() {
                t.abort();
                let _ = t.await;
            }
        }
        self.publish(&instances);
        Ok(())
    }
}
