use std::net::SocketAddr;
use tracing_subscriber::EnvFilter;

/// `rasterveil-api healthcheck [addr]`: exits 0 when `/health` answers 200.
/// Used by the container healthcheck (the runtime image has no shell or curl).
fn healthcheck(addr: &str) -> i32 {
    use std::io::{Read, Write};
    use std::time::Duration;
    let Ok(addr) = addr.parse::<SocketAddr>() else {
        return 2;
    };
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3)) else {
        return 1;
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    if s.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return 1;
    }
    let mut buf = [0u8; 16];
    match s.read(&mut buf) {
        Ok(n) if buf[..n].starts_with(b"HTTP/1.1 200") => 0,
        _ => 1,
    }
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("healthcheck") => std::process::exit(healthcheck(
            &args.next().unwrap_or_else(|| "127.0.0.1:8080".into()),
        )),
        // The only command that needs the schema owner's credentials.
        Some("migrate") => {
            let result = match rasterveil_api::config::Database::from_env() {
                Ok(database) => rasterveil_api::migrate(&database).await,
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                eprintln!("migration failed: {e}");
                std::process::exit(1);
            }
            return;
        }
        _ => {}
    }
    let config = match rasterveil_api::config::Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("configuration error: {e}");
            std::process::exit(2);
        }
    };
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,sqlx=warn,tower_sessions=warn,axum_login=warn"));
    if config.is_production() {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .json()
            .with_current_span(true)
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }

    let bind = config.bind;
    let (state, store) = match rasterveil_api::build_state(config).await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "startup failed");
            std::process::exit(1);
        }
    };
    rasterveil_api::maintenance::spawn(state.clone(), store.clone());
    let app = rasterveil_api::app::router(state, store);

    let listener = match tokio::net::TcpListener::bind(bind).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(error = %e, %bind, "cannot bind");
            std::process::exit(1);
        }
    };
    tracing::info!(%bind, version = env!("CARGO_PKG_VERSION"), "rasterveil-api listening");
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown());
    if let Err(e) = server.await {
        tracing::error!(error = %e, "server error");
        std::process::exit(1);
    }
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { () = ctrl_c => {}, () = term => {} }
    tracing::info!("shutting down");
}
