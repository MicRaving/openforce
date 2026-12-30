// SPDX-License-Identifier: GPL-3.0-or-later
//! `sf-fetch` against `testkit::LocalServer`: resume after a dropped connection, a
//! 200-instead-of-206 restart, corrupted-part detection, 429 honoured, redirect and size
//! limits, cancellation keeping the part, and the https-only refusal (plan §13, L1).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

#[cfg(feature = "net")]
mod net {
    use std::path::PathBuf;
    use std::time::Duration;

    use sf_fetch::testkit::LocalServer;
    use sf_fetch::{
        sha256_hex, CancelToken, Expect, Fetch, FetchError, GetOutcome, Policy, Progress, UreqFetch,
    };

    /// Deterministic bytes (no RNG): a repeating ramp that differs at every offset region.
    fn payload(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 31 + 7) % 251) as u8).collect()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-fetch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn client() -> UreqFetch {
        let mut policy = Policy::loopback_test();
        policy.read_timeout = Duration::from_secs(10);
        policy.connect_timeout = Duration::from_secs(5);
        UreqFetch::with_policy(policy)
    }

    fn server_with(data: &[u8]) -> LocalServer {
        let server = LocalServer::in_memory().unwrap();
        server.add_file("/big.bin", data.to_vec());
        server
    }

    #[test]
    fn get_is_bounded_and_etag_conditional() {
        let data = payload(10_000);
        let server = server_with(&data);
        let client = client();
        let url = server.url("/big.bin");

        let first = client.get(&url, None, 16 << 20).unwrap();
        let GetOutcome::Downloaded(got) = first else {
            panic!("first get downloaded");
        };
        assert_eq!(got.body, data);
        let etag = got.etag.expect("the server sends an ETag");

        match client.get(&url, Some(&etag), 16 << 20).unwrap() {
            GetOutcome::NotModified { .. } => {}
            other => panic!("matching ETag is NotModified, got {other:?}"),
        }
        // A stale ETag gets the body again.
        match client.get(&url, Some("\"stale\""), 16 << 20).unwrap() {
            GetOutcome::Downloaded(_) => {}
            other => panic!("stale ETag downloads, got {other:?}"),
        }
        // Over the bound: refused, by the declared length before the body is read.
        assert!(matches!(
            client.get(&url, None, 100),
            Err(FetchError::TooLarge { limit: 100, .. })
        ));
    }

    #[test]
    fn resume_after_drop_continues_from_the_part_length() {
        let data = payload(10_000);
        let server = server_with(&data);
        server.drop_after(3_000);
        let client = client();
        let url = server.url("/big.bin");
        let dir = scratch("resume");
        let part = dir.join("big.bin.part");
        let expect = Expect::exact(data.len() as u64, &sha256_hex(&data));
        let token = CancelToken::new();

        let dropped = client
            .download(&url, &part, &expect, None, &token, &mut |_| {})
            .unwrap_err();
        assert!(
            matches!(dropped, FetchError::Incomplete { .. }),
            "a dropped body is Incomplete, got {dropped:?}"
        );
        assert_eq!(
            std::fs::metadata(&part).unwrap().len(),
            3_000,
            "the part is kept"
        );

        let done = client
            .download(&url, &part, &expect, None, &token, &mut |_| {})
            .unwrap();
        assert_eq!(done.resumed_from, 3_000);
        assert!(!done.restarted);
        assert_eq!(done.total_bytes, data.len() as u64);
        assert_eq!(std::fs::read(&part).unwrap(), data);
        let range = server
            .requests()
            .get(1)
            .and_then(|r| r.header("range").map(str::to_string));
        assert_eq!(range.as_deref(), Some("bytes=3000-"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_hundred_for_a_range_request_restarts_from_zero() {
        let data = payload(5_000);
        let server = server_with(&data);
        server.set_ignore_range(true);
        let client = client();
        let url = server.url("/big.bin");
        let dir = scratch("restart200");
        let part = dir.join("big.bin.part");
        // A part that is not a prefix of the file: a 206 would corrupt, a 200 restarts.
        std::fs::write(&part, vec![0xAAu8; 2_000]).unwrap();
        let expect = Expect::exact(data.len() as u64, &sha256_hex(&data));
        let token = CancelToken::new();

        let done = client
            .download(&url, &part, &expect, None, &token, &mut |_| {})
            .unwrap();
        assert_eq!(done.resumed_from, 0);
        assert!(done.restarted);
        assert_eq!(std::fs::read(&part).unwrap(), data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupted_part_is_detected_deleted_and_named_by_hash() {
        let data = payload(5_000);
        let server = server_with(&data);
        server.corrupt_after(100);
        let client = client();
        let url = server.url("/big.bin");
        let dir = scratch("corrupt");
        let part = dir.join("big.bin.part");
        let expect = Expect::exact(data.len() as u64, &sha256_hex(&data));

        let err = client
            .download(&url, &part, &expect, None, &CancelToken::new(), &mut |_| {})
            .unwrap_err();
        match err {
            FetchError::HashMismatch {
                expected, actual, ..
            } => {
                assert_eq!(expected, sha256_hex(&data));
                assert_ne!(actual, expected);
            }
            other => panic!("corruption is a HashMismatch, got {other:?}"),
        }
        assert!(
            !part.exists(),
            "corrupt bytes left behind would be resumed into"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rate_limit_429_is_honoured_with_its_retry_after_capped() {
        let server = server_with(&payload(100));
        server.set_status("/big.bin", 429, Some("120"));
        let client = client();
        let err = client
            .get(&server.url("/big.bin"), None, 1 << 20)
            .unwrap_err();
        match err {
            FetchError::RateLimited { retry_after, .. } => {
                assert_eq!(retry_after, Some(Duration::from_secs(60)));
            }
            other => panic!("429 is RateLimited, got {other:?}"),
        }
    }

    #[test]
    fn redirects_are_followed_bounded_and_rechecked() {
        let data = payload(2_000);
        let server = server_with(&data);
        server.redirect("/jump", "/big.bin");
        let client = client();
        match client.get(&server.url("/jump"), None, 1 << 20).unwrap() {
            GetOutcome::Downloaded(got) => {
                assert_eq!(got.body, data);
                assert!(got.final_url.ends_with("/big.bin"), "{}", got.final_url);
            }
            other => panic!("redirect downloads, got {other:?}"),
        }

        // Over the budget: a loop the policy stops after its allowance.
        server.redirect("/loop", "/loop");
        let mut policy = Policy::loopback_test();
        policy.max_redirects = 2;
        let impatient = UreqFetch::with_policy(policy);
        assert!(matches!(
            impatient.get(&server.url("/loop"), None, 1 << 20),
            Err(FetchError::TooManyRedirects { .. })
        ));

        // A redirect from loopback http to a non-loopback http host is refused at the hop.
        server.redirect("/away", "http://example.com/big.bin");
        assert!(matches!(
            client.get(&server.url("/away"), None, 1 << 20),
            Err(FetchError::RefusedScheme { .. })
        ));
    }

    #[test]
    fn oversized_bodies_are_refused_by_the_expectation_mid_stream() {
        let data = payload(10_000);
        let server = server_with(&data);
        let client = client();
        let dir = scratch("oversize");
        let part = dir.join("big.bin.part");
        // The server has more than the expectation allows: refuse, and the part holds less
        // than the expectation (the crossing chunk is never written).
        let err = client
            .download(
                &server.url("/big.bin"),
                &part,
                &Expect::size_only(5_000),
                None,
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap_err();
        assert!(
            matches!(
                err,
                FetchError::SizeMismatch {
                    expected: 5_000,
                    ..
                }
            ),
            "got {err:?}"
        );
        assert!(std::fs::metadata(&part).unwrap().len() <= 5_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_keeps_the_part_and_stops_between_chunks() {
        let data = payload(100_000);
        let server = server_with(&data);
        let client = client();
        let dir = scratch("cancel");
        let part = dir.join("big.bin.part");
        let token = CancelToken::new();
        let token_in_cb = token.clone();
        let expect = Expect::exact(data.len() as u64, &sha256_hex(&data));
        let mut progress = |p: Progress| {
            if p.done > 0 {
                token_in_cb.cancel();
            }
        };
        let err = client
            .download(
                &server.url("/big.bin"),
                &part,
                &expect,
                None,
                &token,
                &mut progress,
            )
            .unwrap_err();
        assert!(matches!(err, FetchError::Cancelled { .. }), "got {err:?}");
        let held = std::fs::metadata(&part).unwrap().len();
        assert!(
            held > 0 && held < data.len() as u64,
            "part holds {held} of {}",
            data.len()
        );
        // And a fresh call resumes from what the cancelled call left.
        let done = client
            .download(
                &server.url("/big.bin"),
                &part,
                &expect,
                None,
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(done.resumed_from, held);
        assert_eq!(std::fs::read(&part).unwrap(), data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn https_only_refuses_plain_http_before_any_connection() {
        let server = server_with(&payload(10));
        let strict = UreqFetch::new(); // default policy: https only
        let url = server.url("/big.bin");
        assert!(matches!(
            strict.get(&url, None, 1 << 20),
            Err(FetchError::RefusedScheme { .. })
        ));
        assert_eq!(server.request_count(), 0, "no connection was made");
    }

    #[test]
    fn a_complete_part_is_proven_without_the_network() {
        let data = payload(4_000);
        let server = server_with(&data);
        let client = client();
        let dir = scratch("complete");
        let part = dir.join("big.bin.part");
        std::fs::write(&part, &data).unwrap();
        let expect = Expect::exact(data.len() as u64, &sha256_hex(&data));
        let before = server.request_count();
        let done = client
            .download(
                &server.url("/big.bin"),
                &part,
                &expect,
                None,
                &CancelToken::new(),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(done.total_bytes, data.len() as u64);
        assert_eq!(server.request_count(), before, "no request was needed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_holds_the_body_until_released() {
        let data = payload(50_000);
        let server = server_with(&data);
        server.pause_after(0);
        let client = client();
        let url = server.url("/big.bin");
        let dir = scratch("pause");
        let part = dir.join("big.bin.part");
        let expect = Expect::exact(data.len() as u64, &sha256_hex(&data));
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result =
                client.download(&url, &part, &expect, None, &CancelToken::new(), &mut |_| {});
            let _ = tx.send(result.map(|done| done.total_bytes));
        });
        // Wait until the request reached the server (it then parks before the first byte).
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while server.request_count() == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(server.request_count(), 1);
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "the download is parked until released"
        );
        server.release();
        let total = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert_eq!(total, data.len() as u64);
        worker.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn served_directory_and_traversal_refusal() {
        let dir = scratch("servedir");
        let inner = dir.join("files");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("mod.ofpak"), payload(1234)).unwrap();
        std::fs::write(dir.join("secret.txt"), b"secret").unwrap();
        let server = LocalServer::serve_dir(&inner).unwrap();
        let client = client();
        match client
            .get(&server.url("/mod.ofpak"), None, 1 << 20)
            .unwrap()
        {
            GetOutcome::Downloaded(got) => assert_eq!(got.body.len(), 1234),
            other => panic!("directory file downloads, got {other:?}"),
        }
        assert!(matches!(
            client.get(&server.url("/../secret.txt"), None, 1 << 20),
            Err(FetchError::Status { status: 404, .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
