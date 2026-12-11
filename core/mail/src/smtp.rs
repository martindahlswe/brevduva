//! SMTP (lettre): signing in to the outgoing server, and sending finished messages as they are (the envelope apart).

use lettre::AsyncSmtpTransport;
use lettre::Tokio1Executor;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};

use crate::{CONNECT_TIMEOUT, Security, Server};

const WHAT: &str = "outgoing mail server";

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct SmtpError(pub String);

/// The transport for `server`, signed in with its login (`login`), or not: a server that offers no AUTH at all (a
/// local relay, a test server) is used without signing in, as nodemailer does.
pub fn transport(server: &Server, login: bool) -> Result<AsyncSmtpTransport<Tokio1Executor>, SmtpError> {
    let params = || {
        TlsParameters::builder(server.host.clone())
            .build_rustls()
            .map_err(|e| SmtpError(format!("TLS could not be set up for {}: {e}", server.host)))
    };
    let tls = match server.security {
        Security::Tls => Tls::Wrapper(params()?),
        Security::Starttls => Tls::Required(params()?),
        Security::None => Tls::None,
    };
    let b = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(server.host.clone())
        .port(server.port)
        .tls(tls)
        .timeout(Some(CONNECT_TIMEOUT));
    Ok(if login { b.credentials(Credentials::new(server.username.clone(), server.password.clone())) } else { b }.build())
}

/// Connects and signs in, then says goodbye.
pub async fn check(server: &Server) -> Result<(), SmtpError> {
    let mut r = tokio::time::timeout(CONNECT_TIMEOUT, transport(server, true)?.test_connection()).await;
    if let Ok(Err(e)) = &r
        && offers_no_login(e)
    {
        r = tokio::time::timeout(CONNECT_TIMEOUT, transport(server, false)?.test_connection()).await;
    }
    match r {
        Err(_) => Err(SmtpError(format!("The {WHAT} {} did not answer in time.", server.host))),
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => Err(SmtpError(format!("The {WHAT} {} closed the connection.", server.host))),
        Ok(Err(e)) => Err(SmtpError(words(server, &e))),
    }
}

/// Sends `raw` (a finished message) from `from` to `to` (the envelope: Bcc recipients included, nothing read from the
/// message's own headers). A server that offers no sign-in is used without one, as in [`check`].
pub async fn send(server: &Server, from: &str, to: &[String], raw: &[u8]) -> Result<(), SmtpError> {
    use lettre::AsyncTransport;
    use lettre::address::{Address, Envelope};
    let addr = |a: &str| a.parse::<Address>().map_err(|_| SmtpError(format!("\"{a}\" is not an address the {WHAT} can be given.")));
    let to: Vec<Address> = to.iter().map(|a| addr(a)).collect::<Result<_, _>>()?;
    let envelope = Envelope::new(Some(addr(from)?), to).map_err(|e| SmtpError(format!("The message has no recipients ({e}).")))?;
    let mut r = transport(server, true)?.send_raw(&envelope, raw).await;
    if let Err(e) = &r
        && offers_no_login(e)
    {
        r = transport(server, false)?.send_raw(&envelope, raw).await;
    }
    r.map(|_| ()).map_err(|e| SmtpError(words(server, &e)))
}

/// The server advertised no AUTH mechanism lettre knows (nodemailer then goes on without signing in).
pub fn offers_no_login(e: &lettre::transport::smtp::Error) -> bool {
    e.is_client() && e.to_string().contains("No compatible authentication mechanism")
}

fn words(server: &Server, e: &lettre::transport::smtp::Error) -> String {
    let code = e.status().map(|c| c.to_string()).unwrap_or_default();
    if code == "535" || code == "534" || code == "530" {
        return "The outgoing mail server did not accept the sign-in. Check the password (or app password) in the account settings.".into();
    }
    if e.is_timeout() {
        return format!("The {WHAT} {} did not answer in time.", server.host);
    }
    if e.is_tls() {
        return format!("A secure connection to the {WHAT} {} could not be made ({e}). Check the security setting and the port.", server.host);
    }
    // a connection error carries the io::Error underneath
    let mut src: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(e);
    while let Some(s) = src {
        if let Some(io) = s.downcast_ref::<std::io::Error>() {
            return crate::connect_error(WHAT, &server.host, server.port, io);
        }
        src = s.source();
    }
    if e.is_permanent() || e.is_transient() {
        return format!("The {WHAT} refused: {e}");
    }
    format!("Could not use the {WHAT} {}: {e}", server.host)
}
