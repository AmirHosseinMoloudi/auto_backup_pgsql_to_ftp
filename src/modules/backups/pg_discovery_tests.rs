use super::{
    endpoints_match, parse_pg_lsclusters_ports, parse_proc_net_tcp_loopback_ports,
    parse_socket_port,
};

#[test]
fn parses_unix_socket_ports_ignoring_locks() {
    assert_eq!(parse_socket_port(".s.PGSQL.5432"), Some(5432));
    assert_eq!(parse_socket_port(".s.PGSQL.55433"), Some(55433));
    assert_eq!(parse_socket_port(".s.PGSQL.5432.lock"), None);
    assert_eq!(parse_socket_port(".s.PGSQL.0"), None);
    assert_eq!(parse_socket_port("other.sock"), None);
}

#[test]
fn parses_proc_net_tcp_loopback_and_wildcard_listeners() {
    let sample = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:D889 00000000:0000 0A 00000000:00000000 00:00000000 00000000   1000        0 12345
   1: 00000000:1538 00000000:0000 0A 00000000:00000000 00:00000000 00000000    999        0 12346
   2: 0200A8C0:1539 00000000:0000 0A 00000000:00000000 00:00000000 00000000    999        0 12347
   3: 0100007F:153A 00000000:0000 01 00000000:00000000 00:00000000 00000000    999        0 12348
";
    // 0xD889 = 55433, 0x1538 = 5432; row 2 is non-loopback 192.168.0.2; row 3 is ESTABLISHED (01)
    assert_eq!(parse_proc_net_tcp_loopback_ports(sample), vec![55433, 5432]);
}

#[test]
fn parses_pg_lsclusters_output() {
    let sample = "\
17 main 5432 online postgres /var/lib/postgresql/17/main /var/log/postgresql/17-main.log
18 analytics 5433 down postgres /var/lib/postgresql/18/analytics /var/log/postgresql/18-analytics.log
";
    assert_eq!(parse_pg_lsclusters_ports(sample), vec![5432, 5433]);
}

#[test]
fn normalizes_local_endpoints_for_dedup() {
    assert!(endpoints_match("localhost", 55433, "127.0.0.1", 55433));
    assert!(endpoints_match("::1", 5432, "127.0.0.1", 5432));
    assert!(!endpoints_match("localhost", 5432, "127.0.0.1", 5433));
    assert!(!endpoints_match("db.internal", 5432, "127.0.0.1", 5432));
}
