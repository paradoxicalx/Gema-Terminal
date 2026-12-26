//! How the VNC client asks for screen updates, against servers that behave
//! like real ones on a busy desktop.

use std::time::Duration;

use gema_remote::{Framebuffer, RemoteEvent, VncSession};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

const W: u16 = 640;
const H: u16 = 384;
const TILE: u16 = 64;

async fn handshake(s: &mut DuplexStream) {
    s.write_all(b"RFB 003.008\n").await.unwrap();
    let mut ver = [0u8; 12];
    s.read_exact(&mut ver).await.unwrap();
    s.write_all(&[1, 1]).await.unwrap();
    assert_eq!(s.read_u8().await.unwrap(), 1);
    s.write_u32(0).await.unwrap();
    let _shared = s.read_u8().await.unwrap();
    s.write_u16(W).await.unwrap();
    s.write_u16(H).await.unwrap();
    s.write_all(&[32, 24, 0, 1]).await.unwrap();
    s.write_all(&[0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])
        .await
        .unwrap();
    s.write_u32(4).await.unwrap();
    s.write_all(b"test").await.unwrap();
}

/// Reads client messages until an update request; returns its incremental flag.
async fn next_request(s: &mut DuplexStream) -> Option<bool> {
    loop {
        let skip = match s.read_u8().await.ok()? {
            0 => 19,
            2 => {
                let _pad = s.read_u8().await.ok()?;
                let mut offered = vec![0u8; usize::from(s.read_u16().await.ok()?) * 4];
                s.read_exact(&mut offered).await.ok()?;
                assert!(
                    offered.chunks(4).any(|c| c == (-239i32).to_be_bytes()),
                    "the cursor encoding was not offered"
                );
                0
            }
            3 => {
                let incremental = s.read_u8().await.ok()? != 0;
                let mut region = [0u8; 8];
                s.read_exact(&mut region).await.ok()?;
                return Some(incremental);
            }
            other => panic!("unexpected client message {other}"),
        };
        let mut buf = vec![0u8; skip];
        s.read_exact(&mut buf).await.ok()?;
    }
}

fn header(rect: [u16; 4], encoding: i32) -> Vec<u8> {
    let mut b: Vec<u8> = rect.iter().flat_map(|v| v.to_be_bytes()).collect();
    b.extend(encoding.to_be_bytes());
    b
}

fn raw(x: u16, y: u16, w: u16, h: u16, shade: u8) -> Vec<u8> {
    let mut b = header([x, y, w, h], 0);
    b.extend([shade, shade, shade, 0].repeat(usize::from(w) * usize::from(h)));
    b
}

fn update(rects: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0, 0];
    b.extend((rects.len() as u16).to_be_bytes());
    b.extend(rects.concat());
    b
}

fn whole_screen(shade: u8) -> Vec<u8> {
    let mut rects = Vec::new();
    for y in (0..H).step_by(TILE.into()) {
        for x in (0..W).step_by(TILE.into()) {
            rects.push(raw(x, y, TILE, TILE, shade));
        }
    }
    update(&rects)
}

fn black_pixels(fb: &Framebuffer) -> usize {
    fb.rgba().chunks(4).filter(|p| p[0] == 0).count()
}

/// Runs the session until every pixel was painted, or the time is up.
async fn paint(session: &mut VncSession, limit: Duration) -> Framebuffer {
    let mut fb = Framebuffer::new();
    let deadline = tokio::time::Instant::now() + limit;
    while fb.width() == 0 || black_pixels(&fb) > 0 {
        match tokio::time::timeout_at(deadline, session.recv()).await {
            Err(_) => break,
            Ok(Some(RemoteEvent::Disconnected(why))) => panic!("disconnected: {why:?}"),
            Ok(event) => {
                fb.apply(&event.expect("session ended"));
            }
        }
    }
    fb
}

/// Some servers only keep the newest request: an "only what changed" request
/// sent before the first full picture was answered replaces it.
#[tokio::test]
async fn first_full_picture_is_not_cancelled_by_our_own_requests() {
    let (client, mut s) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        handshake(&mut s).await;
        let mut incremental = next_request(&mut s).await.unwrap();
        // Busy server: takes a moment to answer and honours the last request.
        let busy = tokio::time::sleep(Duration::from_millis(300));
        tokio::pin!(busy);
        loop {
            tokio::select! {
                _ = &mut busy => break,
                Some(kind) = next_request(&mut s) => incremental = kind,
            }
        }
        loop {
            let reply = if incremental {
                update(&[raw(64, 64, TILE, TILE, 90)])
            } else {
                whole_screen(50)
            };
            if s.write_all(&reply).await.is_err() {
                return;
            }
            let Some(kind) = next_request(&mut s).await else {
                return;
            };
            incremental = kind;
        }
    });
    let mut session = VncSession::connect_stream(client, None).await.unwrap();
    let fb = paint(&mut session, Duration::from_secs(3)).await;
    assert_eq!(black_pixels(&fb), 0, "parts of the screen stayed black");
}

/// After a size change the picture is undefined until asked for in full.
#[tokio::test]
async fn full_picture_is_requested_again_after_the_desktop_changes_size() {
    let (client, mut s) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        handshake(&mut s).await;
        assert_eq!(next_request(&mut s).await, Some(false));
        s.write_all(&whole_screen(50)).await.unwrap();
        next_request(&mut s).await.unwrap();
        // DesktopSize: the desktop is now half as wide.
        s.write_all(&update(&[header([0, 0, W / 2, H], -223)]))
            .await
            .unwrap();
        while let Some(incremental) = next_request(&mut s).await {
            let reply = if incremental {
                update(&[raw(0, 0, 8, 8, 90)])
            } else {
                update(&[raw(0, 0, W / 2, H, 70)])
            };
            if s.write_all(&reply).await.is_err() {
                return;
            }
        }
    });
    let mut session = VncSession::connect_stream(client, None).await.unwrap();
    let mut fb = Framebuffer::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while fb.width() != W / 2 || black_pixels(&fb) > 0 {
        let event = tokio::time::timeout_at(deadline, session.recv())
            .await
            .expect("the resized desktop stayed black")
            .expect("session ended");
        fb.apply(&event);
    }
}

/// Requests must follow the server's pace instead of piling up while it works.
#[tokio::test]
async fn a_slow_server_is_not_flooded_with_requests() {
    let (client, mut s) = tokio::io::duplex(1 << 20);
    let (count_tx, count_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        handshake(&mut s).await;
        next_request(&mut s).await.unwrap();
        let mut extra = 0;
        let quiet = tokio::time::sleep(Duration::from_secs(1));
        tokio::pin!(quiet);
        loop {
            tokio::select! {
                _ = &mut quiet => break,
                Some(_) = next_request(&mut s) => extra += 1,
            }
        }
        let _ = count_tx.send(extra);
        while next_request(&mut s).await.is_some() {}
    });
    let _session = VncSession::connect_stream(client, None).await.unwrap();
    let extra = count_rx.await.unwrap();
    assert!(
        extra <= 2,
        "{extra} requests while the server was still busy"
    );
}

/// Many small tiles must arrive as fast as the network, not a few per tick.
#[tokio::test]
async fn many_small_tiles_arrive_quickly() {
    let (client, mut s) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        handshake(&mut s).await;
        next_request(&mut s).await.unwrap();
        let mut rects = Vec::new();
        for y in (0..H).step_by(8) {
            for x in (0..W).step_by(8) {
                rects.push(raw(x, y, 8, 8, 60));
            }
        }
        s.write_all(&update(&rects)).await.unwrap();
        while next_request(&mut s).await.is_some() {}
    });
    let mut session = VncSession::connect_stream(client, None).await.unwrap();
    // 3840 tiles; two per 8 ms would take 15 seconds.
    let fb = paint(&mut session, Duration::from_secs(4)).await;
    assert_eq!(black_pixels(&fb), 0);
}

/// Cursor pseudo-encoding: `rect` is hotspot + size, then pixels, then a mask.
fn cursor(hot: (u16, u16), size: (u16, u16), pixels: &[[u8; 4]], mask: &[u8]) -> Vec<u8> {
    let mut b = header([hot.0, hot.1, size.0, size.1], -239);
    b.extend(pixels.concat());
    b.extend(mask);
    b
}

/// The pointer is drawn locally so it never lags behind the network; the
/// server has to be told, and its shape must reach the UI.
#[tokio::test]
async fn cursor_shape_is_requested_and_delivered() {
    let (client, mut s) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        handshake(&mut s).await;
        next_request(&mut s).await.unwrap();
        // 2x1 arrow: first pixel opaque red, second one transparent.
        let shape = cursor((1, 0), (2, 1), &[[255, 0, 0, 0], [9, 9, 9, 0]], &[0x80]);
        s.write_all(&update(&[shape])).await.unwrap();
        // An empty shape, then an absurdly large one.
        s.write_all(&update(&[cursor((0, 0), (0, 0), &[], &[])]))
            .await
            .unwrap();
        let big = cursor((0, 0), (600, 1), &[[1, 2, 3, 0]; 600], &[0xff; 75]);
        s.write_all(&update(&[big])).await.unwrap();
        while next_request(&mut s).await.is_some() {}
    });
    let mut session = VncSession::connect_stream(client, None).await.unwrap();
    let mut shapes = Vec::new();
    while shapes.len() < 3 {
        let event = tokio::time::timeout(Duration::from_secs(3), session.recv())
            .await
            .expect("no cursor shape arrived")
            .expect("session ended");
        if let RemoteEvent::Cursor(shape) = event {
            shapes.push(shape);
        }
    }
    let shape = shapes[0].as_ref().expect("a visible cursor");
    assert_eq!((shape.width(), shape.height()), (2, 1));
    assert_eq!(shape.hotspot(), (1, 0));
    assert_eq!(shape.rgba()[..4], [255, 0, 0, 255]);
    assert_eq!(shape.rgba()[7], 0, "masked out pixels are transparent");
    // Nothing usable: the UI falls back to the normal pointer.
    assert_eq!(shapes[1..], [None, None]);
}
