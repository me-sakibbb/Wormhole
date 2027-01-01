#![cfg(windows)]
use std::time::Duration;
use wormhole_ipc::{Body, Message, Reply, connect, read_frame, serve, write_frame};

fn ask() -> std::io::Result<Reply> {
    let mut pipe = connect()?;
    write_frame(&mut pipe, &serde_json::to_vec(&Message { v: 1, id: 7, body: Body::Ping })?)?;
    Ok(serde_json::from_slice(&read_frame(&mut pipe)?)?)
}

/// Visitors that leave at any moment or send nonsense must not end browser capture.
#[tokio::test(flavor = "multi_thread")]
async fn rude_visitors_do_not_end_the_service() {
    // SAFETY: no other thread of this test reads the environment yet.
    unsafe { std::env::set_var("WORMHOLE_PIPE", format!("test{}", std::process::id())) };
    tokio::spawn(serve(|m: Message| async move { Reply { id: m.id, ok: true, ..Default::default() } }));
    tokio::time::sleep(Duration::from_millis(200)).await;
    tokio::task::spawn_blocking(|| {
        for i in 0..300 {
            if let Ok(mut pipe) = connect()
                && i % 3 > 0
            {
                // Nonsense, or the beginning of something.
                let _ = std::io::Write::write_all(&mut pipe, if i % 3 == 1 { &[255; 9] } else { &[9, 0] });
            }
        }
        for _ in 0..50 {
            if ask().is_ok_and(|r| r.id == 7 && r.ok) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the service has ended");
    })
    .await
    .unwrap();
}
