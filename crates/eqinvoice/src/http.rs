use std::time::Duration;
use std::{env, fs};

use ureq::Agent;
use ureq::http::Response;
use ureq::tls::{PemItem, RootCerts, TlsConfig, parse_pem};

use crate::errors::{Error, Result, unavailable};
use crate::protocol::USER_AGENT;

pub const TIMEOUT: Duration = Duration::from_secs(30);
const TRUSTED_FILE: &str = "SSL_CERT_FILE";

/// The certificates SSL_CERT_FILE names, as a network that inspects TLS asks, or Mozilla's.
fn trusted() -> RootCerts {
    let named = env::var_os(TRUSTED_FILE).and_then(|path| fs::read(path).ok()).unwrap_or_default();
    let held: Vec<_> = parse_pem(&named)
        .filter_map(|item| match item {
            Ok(PemItem::Certificate(certificate)) => Some(certificate),
            _ => None,
        })
        .collect();
    if held.is_empty() { RootCerts::WebPki } else { RootCerts::new_with_certs(&held) }
}

pub(crate) struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// What asks a server, whose every wait lasts at most the timeout.
pub(crate) fn agent(timeout: Duration) -> Agent {
    let config = Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        .tls_config(TlsConfig::builder().root_certs(trusted()).build())
        .timeout_connect(Some(timeout))
        .timeout_per_read(Some(timeout))
        .timeout_per_write(Some(timeout))
        .build();
    config.into()
}

pub(crate) fn read(
    answered: std::result::Result<Response<ureq::Body>, ureq::Error>,
) -> std::result::Result<Answer, ureq::Error> {
    let mut response = answered?;
    let body = response.body_mut().read_to_vec()?;
    Ok(Answer { status: response.status().as_u16(), body })
}

fn unreachable(broken: ureq::Error) -> Error {
    unavailable(format!("the SRI could not be reached: {broken}"))
}

/// One of the SRI's servers.
pub(crate) struct Client {
    agent: Agent,
    host: String,
}

impl Client {
    pub fn new(host: &str, timeout: Duration) -> Self {
        Self { agent: agent(timeout), host: host.trim_end_matches('/').to_owned() }
    }

    pub fn get(&self, path: &str, query: (&str, &str)) -> Result<Answer> {
        let asked = self.agent.get(format!("{}{path}", self.host)).query(query.0, query.1);
        read(asked.header("Accept", "application/json").call()).map_err(unreachable)
    }

    pub fn post(&self, path: &str, body: &str) -> Result<Answer> {
        let asked = self
            .agent
            .post(format!("{}{path}", self.host))
            .header("Content-Type", "text/xml; charset=utf-8")
            .header("SOAPAction", "\"\"");
        read(asked.send(body)).map_err(unreachable)
    }
}
