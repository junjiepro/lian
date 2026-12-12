use lian_core::DaemonInfo;

#[test]
fn daemon_connection_urls_normalize_bind_addresses() {
    for (host, destination) in [
        ("127.0.0.1", "127.0.0.1"),
        ("0.0.0.0", "127.0.0.1"),
        ("::", "[::1]"),
        ("[::]", "[::1]"),
        ("::1", "[::1]"),
        ("[::1]", "[::1]"),
        ("2001:db8::1", "[2001:db8::1]"),
    ] {
        let info = DaemonInfo {
            node_id: String::new(),
            hostname: String::new(),
            host: host.into(),
            port: 47291,
            token: String::new(),
            ipc_path: None,
            public_key: String::new(),
            pid: 0,
            version: String::new(),
            started_at: 0,
        };
        assert_eq!(info.base_url(), format!("http://{destination}:47291"));
        assert_eq!(
            info.ws_url(),
            format!("ws://{destination}:47291/v1/ws?token=")
        );
    }
}
