//! Agent integration tests using local workspaces and dummy credentials.

use crate::{AgentBuildContext, AgentDefaults, mock::MockModel};
use reloaded_code_agents::{AgentCatalog, AgentLoader, AgentRuntimeBuilder};
use reloaded_code_core::{CredentialResolver, models::*};
use std::{path::Path, sync::Arc};

pub(crate) fn scripted(
    root: &Path,
    runtime: AgentRuntimeBuilder,
    script: MockModel,
) -> AgentBuildContext {
    context(root, runtime, ProviderType::Unknown, "", &[], "").with_model_override(script)
}

pub(crate) fn context(
    root: &Path,
    runtime: AgentRuntimeBuilder,
    api: ProviderType,
    url: &str,
    vars: &[&str],
    key: &str,
) -> AgentBuildContext {
    let providers = [ProviderSource::new(
        "fixture",
        ProviderInfo {
            api_url: url.into(),
            api_type: api,
            env_vars: vars.iter().map(|s| s.to_string()).collect(),
        },
    )];
    let models = [ProviderModelSource::new(
        ProviderIdx::new(0),
        "team/model",
        ModelInfo {
            modalities: Modality::TEXT,
            max_input: 8192,
            max_output: 2048,
            temperature: None,
            top_p: None,
        },
    )];
    let mut credentials = CredentialResolver::without_env();
    credentials.set_override("EMPTY_TOKEN", "  ");
    credentials.set_override("TEST_API_KEY", key);
    AgentBuildContext::new(
        Arc::new(runtime.build().unwrap()),
        Arc::new(ModelCatalog::build(&providers, &models).unwrap()),
        Arc::new(credentials),
        Arc::from(root),
    )
}

pub(crate) fn runtime(permissions: &str) -> AgentRuntimeBuilder {
    let mut catalog = AgentCatalog::new();
    let doc = format!(
        "---\nmode: primary\ndescription: Test agent\npermission:\n{permissions}\n---\nSystem rules."
    );
    AgentLoader::new()
        .add_from_str(&mut catalog, doc, "agent")
        .unwrap();
    AgentRuntimeBuilder::new()
        .catalog(catalog)
        .defaults(AgentDefaults::with_model("fixture/team/model"))
}

#[cfg(any(
    feature = "openai-completions",
    feature = "openai-responses",
    feature = "anthropic",
    feature = "webfetch"
))]
pub(crate) mod server {
    //! Serves a fixed sequence of HTTP replies and captures the requests.

    use core::time::Duration;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc::{self, Receiver};

    /// One local HTTP listener and its captured requests.
    pub(crate) struct Server {
        pub url: String,
        requests: Receiver<(String, Vec<u8>)>,
    }

    impl Server {
        /// Serves one response per connection.
        ///
        /// # Arguments
        ///
        /// - `replies`: response bodies in request order.
        ///
        /// # Returns
        ///
        /// A local URL and the request receiver.
        pub fn start(replies: Vec<String>) -> Self {
            Self::serve(replies, None)
        }

        #[cfg(feature = "openai-completions")]
        pub fn paused(first: String, rest: String) -> (Self, mpsc::Sender<()>) {
            let (resume, wait) = mpsc::channel();
            let offset = first.len();
            let server = Self::serve(vec![first + &rest], Some((offset, wait)));
            (server, resume)
        }

        fn serve(replies: Vec<String>, mut pause: Option<(usize, Receiver<()>)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/v1", listener.local_addr().unwrap());
            let (sender, requests) = mpsc::channel();
            std::thread::spawn(move || {
                for body in replies {
                    let (mut socket, _) = listener.accept().unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut reader = BufReader::new(&socket);
                    let mut headers = String::new();
                    while !headers.ends_with("\r\n\r\n") {
                        assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
                    }

                    let length = headers
                        .lines()
                        .filter_map(|s| s.split_once(':'))
                        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                        .map_or(0, |(_, value)| value.trim().parse().unwrap());
                    let mut input = vec![0; length];
                    reader.read_exact(&mut input).unwrap();
                    sender.send((headers, input)).unwrap();
                    write!(socket, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
                    if let Some((offset, wait)) = pause.take() {
                        socket.write_all(&body.as_bytes()[..offset]).unwrap();
                        socket.flush().unwrap();
                        wait.recv_timeout(Duration::from_secs(5)).unwrap();
                        socket.write_all(&body.as_bytes()[offset..]).unwrap();
                    } else {
                        socket.write_all(body.as_bytes()).unwrap();
                    }
                }
            });
            Self { url, requests }
        }

        /// Waits up to five seconds for the next captured headers and body.
        pub fn request(&self) -> (String, Vec<u8>) {
            self.requests.recv_timeout(Duration::from_secs(5)).unwrap()
        }
    }
}

#[cfg(any(
    feature = "openai-completions",
    feature = "openai-responses",
    feature = "anthropic"
))]
pub(crate) mod http {
    use super::{context, runtime, server::Server};
    use crate::Agent;
    use core::fmt::Write;
    use reloaded_code_core::models::ProviderType;
    use serde_json::Value;
    use tempfile::TempDir;

    pub(crate) struct Fixture {
        server: Server,
        pub(crate) root: TempDir,
        pub(crate) agent: Agent,
    }

    impl Fixture {
        pub(crate) fn new(api: ProviderType, replies: Vec<String>) -> Self {
            Self::with_permissions(api, replies, "  read: allow\n  write: allow")
        }
        pub(crate) fn with_permissions(
            api: ProviderType,
            replies: Vec<String>,
            permissions: &str,
        ) -> Self {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("source"), "resolve_entry").unwrap();
            let server = Server::start(replies);
            let vars = ["REGION", "EMPTY_TOKEN", "TEST_API_KEY"];
            let build = context(
                root.path(),
                runtime(permissions),
                api,
                &format!("{}/", server.url),
                &vars,
                "dummy",
            );
            let agent = build.build("agent").unwrap();
            Self {
                server,
                root,
                agent,
            }
        }

        pub(crate) fn request(&self, path: &str) -> Value {
            let (headers, body) = self.server.request();
            assert!(
                headers.starts_with(&format!("POST /v1/{path} HTTP/1.1")),
                "{headers}"
            );
            let headers = headers.to_ascii_lowercase();
            if path == "messages" {
                assert!(headers.contains("x-api-key: dummy\r\n"));
                assert!(headers.contains("anthropic-version: 2023-06-01\r\n"));
                assert!(!headers.contains("authorization:"));
            } else {
                assert!(headers.contains("authorization: bearer dummy\r\n"));
            }

            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["model"], "team/model");
            assert_eq!(request["stream"], true);
            request
        }
    }

    pub(crate) fn stream(events: &[Value]) -> String {
        let mut body = String::new();
        for event in events {
            let _ = write!(body, "data: {event}\n\n");
        }

        body
    }
}
