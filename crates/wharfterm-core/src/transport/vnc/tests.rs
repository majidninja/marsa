use std::time::Duration;

use tokio::io::DuplexStream;

use super::*;

/// The server's side up to its screen of `size`, taking `password`.
async fn serve(far: &mut DuplexStream, password: Option<&str>, size: (u16, u16)) {
    far.write_all(b"RFB 003.008\n").await.unwrap();
    let mut version = [0; 12];
    far.read_exact(&mut version).await.unwrap();
    assert_eq!(&version, b"RFB 003.008\n");
    match password {
        None => {
            far.write_all(&[2, 16, NO_AUTH]).await.unwrap();
            assert_eq!(far.read_u8().await.unwrap(), NO_AUTH);
        }
        Some(password) => {
            far.write_all(&[2, 19, VNC_AUTH]).await.unwrap();
            assert_eq!(far.read_u8().await.unwrap(), VNC_AUTH);
            let challenge = *b"0123456789abcdef";
            far.write_all(&challenge).await.unwrap();
            let mut got = [0; 16];
            far.read_exact(&mut got).await.unwrap();
            if got != answer(challenge, password) {
                far.write_all(&[0, 0, 0, 1, 0, 0, 0, 2]).await.unwrap();
                far.write_all(b"no").await.unwrap();
                return;
            }
        }
    }
    far.write_all(&[0; 4]).await.unwrap();
    assert_eq!(far.read_u8().await.unwrap(), 1);
    far.write_u16(size.0).await.unwrap();
    far.write_u16(size.1).await.unwrap();
    far.write_all(&[0; 16]).await.unwrap();
    far.write_all(&[0, 0, 0, 3]).await.unwrap();
    far.write_all(b"lab").await.unwrap();
    // The pixel format, the encodings, the first request.
    let mut hello = vec![0; 20 + 4 + 8 * 4 + 10];
    far.read_exact(&mut hello).await.unwrap();
    assert_eq!((hello[0], hello[20], hello[56]), (0, 2, 3));
}

fn head(area: (u16, u16, u16, u16), encoding: i32) -> Vec<u8> {
    let mut out: Vec<u8> =
        [area.0, area.1, area.2, area.3].iter().flat_map(|n| n.to_be_bytes()).collect();
    out.extend(encoding.to_be_bytes());
    out
}

async fn within<T>(doing: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), doing).await.expect("in time")
}

#[test]
fn a_challenge_is_answered_as_other_clients_do() {
    // The first half is what `openssl enc -des-ecb` makes of eight zeros.
    let got = answer([0; 16], "password");
    assert_eq!(got[..8], [0xff, 0x97, 0x50, 0x2e, 0x94, 0x22, 0xf0, 0x89]);
    assert_eq!(got[..8], got[8..]);
    assert_eq!(answer([7; 16], "password"), answer([7; 16], "password and more"));
    assert_ne!(answer([7; 16], "passwor"), answer([7; 16], "password"));
}

#[tokio::test]
async fn a_password_is_asked_for_and_checked() {
    let attempt = async |typed: Option<&str>| {
        let (near, mut far) = tokio::io::duplex(4096);
        let server = tokio::spawn(async move {
            serve(&mut far, Some("secret"), (4, 4)).await;
            far
        });
        let result = within(connect(Box::new(near), typed)).await;
        if typed.is_none() {
            server.abort();
        }
        result
    };
    assert!(matches!(attempt(None).await, Err(Error::Auth(_))));
    assert!(matches!(attempt(Some("wrong")).await, Err(Error::Auth(_))));
    let (_session, desktop) = attempt(Some("secret")).await.unwrap();
    let frame = desktop.frame();
    assert_eq!((frame.width, frame.name.as_str()), (4, "lab"));
}

#[tokio::test]
async fn pictures_keys_and_the_clipboard_go_through() {
    let (near, mut far) = tokio::io::duplex(1 << 16);
    let (connected, mut far) = within(async {
        let server = async {
            serve(&mut far, None, (70, 20)).await;
            far
        };
        tokio::join!(connect(Box::new(near), None), server)
    })
    .await;
    let (mut session, desktop) = connected.unwrap();

    let mut update = vec![0, 0, 0, 5];
    update.extend(head((0, 0, 2, 1), RAW));
    update.extend([9, 8, 7, 0, 6, 5, 4, 0]);
    update.extend(head((10, 1, 2, 1), COPY_RECT));
    update.extend([0, 0, 0, 0]);
    // One tile: green, with a red rectangle of 2 x 1 at 1, 2.
    update.extend(head((20, 0, 16, 16), HEXTILE));
    update.extend([2 | 4 | 8, 0, 255, 0, 0, 255, 0, 0, 0, 1, 0x12, 0x10]);
    // Two tiles: one colour; then two colours, one bit a pixel.
    let mut plain = vec![1, 0, 0, 200];
    plain.extend([2, 1, 1, 1, 2, 2, 2]);
    plain.extend([0b0100_0000; 4]);
    update.extend(head((0, 16, 70, 4), ZRLE));
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&plain, 6);
    update.extend((packed.len() as u32).to_be_bytes());
    update.extend(&packed);
    update.extend(head((1, 0, 2, 1), CURSOR));
    update.extend([1, 2, 3, 0, 4, 5, 6, 0, 0b0100_0000]);
    far.write_all(&update).await.unwrap();
    assert_eq!(within(session.next_event()).await, Some(Event::Data(Vec::new())));
    {
        let frame = desktop.frame();
        let at = |x: usize, y: usize| {
            let at = (y * 70 + x) * 4;
            [frame.pixels[at], frame.pixels[at + 1], frame.pixels[at + 2]]
        };
        assert_eq!((at(0, 0), at(1, 0)), ([9, 8, 7], [6, 5, 4]));
        assert_eq!((at(10, 1), at(11, 1)), ([9, 8, 7], [6, 5, 4]));
        assert_eq!((at(20, 0), at(21, 2)), ([0, 255, 0], [255, 0, 0]));
        assert_eq!((at(22, 2), at(23, 2)), ([255, 0, 0], [0, 255, 0]));
        assert_eq!((at(63, 19), at(64, 19), at(65, 19)), ([0, 0, 200], [1; 3], [2; 3]));
        let shape = frame.shape.clone().unwrap();
        assert_eq!((shape.hot, shape.pixels[3], shape.pixels[7]), ((1, 0), 0, 255));
    }
    // More is asked for.
    let mut ask = [0; 10];
    far.read_exact(&mut ask).await.unwrap();
    assert_eq!(ask, [3, 1, 0, 0, 0, 0, 0, 70, 0, 20]);

    desktop.press(Key::Char('é'));
    desktop.act(Act::Wheel { x: 3, y: 4, right: 0, down: -1 });
    let mut keys = [0; 16 + 12];
    within(far.read_exact(&mut keys)).await.unwrap();
    assert_eq!(keys[..16], [4, 1, 0, 0, 0, 0, 0, 0xe9, 4, 0, 0, 0, 0, 0, 0, 0xe9]);
    assert_eq!(keys[16..], [5, 8, 0, 3, 0, 4, 5, 0, 0, 3, 0, 4]);

    // The clipboard as Latin-1, then as Unicode.
    far.write_all(&[3, 0, 0, 0, 0, 0, 0, 1, 0xe9]).await.unwrap();
    within(session.next_event()).await;
    assert_eq!(desktop.frame().copied.take().as_deref(), Some("é"));
    let message = |flags: u32, body: &[u8]| {
        let mut out = clip_message(flags, body);
        out[0] = 3;
        out
    };
    far.write_all(&message(clip::CAPS | clip::TEXT, &[0; 4])).await.unwrap();
    within(session.next_event()).await;
    desktop.act(Act::Copied("مرسى\n".into()));
    let mut said = [0; 16 + 12];
    within(far.read_exact(&mut said)).await.unwrap();
    far.write_all(&message(clip::REQUEST | clip::TEXT, &[])).await.unwrap();
    let mut start = [0; 8];
    within(far.read_exact(&mut start)).await.unwrap();
    let length = i32::from_be_bytes(start[4..].try_into().unwrap()).unsigned_abs();
    let mut body = vec![0; length as usize];
    within(far.read_exact(&mut body)).await.unwrap();
    // What we sent is what we would take.
    far.write_all(&message(clip::PROVIDE | clip::TEXT, &body[4..])).await.unwrap();
    within(async {
        while desktop.frame().copied.is_none() {
            session.next_event().await;
        }
    })
    .await;
    assert_eq!(desktop.frame().copied.take().as_deref(), Some("مرسى\n"));

    drop(far);
    let end = within(async {
        loop {
            if let Some(Event::Closed(reason)) = session.next_event().await {
                return reason;
            }
        }
    });
    assert!(matches!(end.await, CloseReason::Error(why) if why.contains("closed")));
}

#[test]
fn damaged_pictures_are_refused() {
    let mut frame = Frame::default();
    frame.resize(64, 64).unwrap();
    let area = Area::new(0, 0, 64, 64);
    for data in [&[][..], &[0, 1], &[17], &[129], &[128, 1, 2, 3, 255], &[2, 1, 1, 1, 2, 2, 2, 0]] {
        assert!(zrle(&mut frame, area, data).is_err(), "{data:?}");
    }
    // A run longer than the tile, and a colour that is not in the palette.
    let mut long = vec![128, 1, 2, 3];
    long.extend([255; 20]);
    long.push(0);
    zrle(&mut frame, area, &long).unwrap();
    let mut state = InflateState::new_boxed(DataFormat::Zlib);
    assert!(unpacked(&mut state, &[1, 2, 3, 4], 100).is_err());
    let mut state = InflateState::new_boxed(DataFormat::Zlib);
    let bomb = miniz_oxide::deflate::compress_to_vec_zlib(&vec![0; 1 << 20], 6);
    assert!(unpacked(&mut state, &bomb, 100_000).is_err());
}

/// A real server: `WHARFTERM_VNC=host:port`, `WHARFTERM_VNC_PASSWORD`.
#[tokio::test]
#[ignore = "needs a VNC server"]
async fn a_real_server_shows_its_screen() {
    let address = std::env::var("WHARFTERM_VNC").expect("WHARFTERM_VNC");
    let password = std::env::var("WHARFTERM_VNC_PASSWORD").ok();
    let wire = tokio::net::TcpStream::connect(address).await.unwrap();
    let (mut session, desktop) = connect(Box::new(wire), password.as_deref()).await.unwrap();
    within(session.next_event()).await;
    {
        let frame = desktop.frame();
        eprintln!("{} x {} {:?}", frame.width, frame.height, frame.name);
    }
    desktop.act(Act::Resize { width: 900, height: 700, scale: 100 });
    within(async {
        while desktop.frame().width != 900 {
            assert!(!matches!(session.next_event().await, Some(Event::Closed(_)) | None));
        }
    })
    .await;
    // Let the new picture come, then see that it is not all black.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let bright = desktop.frame().pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > 40).count();
    assert!(bright > 100, "{bright} bright pixels");
}
