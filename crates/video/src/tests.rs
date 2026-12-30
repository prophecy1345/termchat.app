use super::*;

/// A bright square that moves over a slope, with some grain.
fn frame(step: VideoStep, n: usize) -> Frame {
    let (width, height) = step.size();
    let mut seed = n as u32 + 1;
    let y = (0..width * height).map(|i| {
        let (x, y) = (i % width, i / width);
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let grain = (seed >> 29) as u8;
        let square = x.abs_diff(100 + n * 4 % 150) < 40 && y.abs_diff(120) < 40;
        grain + if square { 200 } else { (x / 8 + y / 8) as u8 }
    });
    let colours = |at: usize| vec![at as u8; width / 2 * (height / 2)];
    Frame {
        width,
        height,
        y: y.collect(),
        u: colours(100),
        v: colours(150),
    }
}

fn pictures(step: VideoStep, fast: bool, count: usize) -> Vec<Picture> {
    let mut encoder = Encoder::new(step, fast).unwrap();
    (0..count)
        .map(|n| encoder.encode(&frame(step, n), n == 10).unwrap())
        .collect()
}

/// The mean difference of two brightnesses.
fn apart(a: &Frame, b: &Frame) -> f64 {
    let sum: u64 = (a.y.iter().zip(&b.y))
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    sum as f64 / a.y.len() as f64
}

#[test]
fn a_camera_comes_back() {
    for step in [VideoStep::High, VideoStep::Low] {
        for fast in [false, true] {
            let mut decoder = Decoder::new();
            for (n, p) in pictures(step, fast, 20).iter().enumerate() {
                assert_eq!(p.whole, [0, 10].contains(&n).then_some(step), "{n}");
                let back = decoder.decode(p).unwrap();
                let far = apart(&back, &frame(step, n));
                assert!(far < 8.0, "{step:?} {n}: {far}");
            }
        }
    }
}

/// On average, and only about: the engine skips pictures when they pile up.
#[test]
fn the_camera_fits_its_packets() {
    for step in [VideoStep::High, VideoStep::Low] {
        let all: usize = (pictures(step, false, 90).iter())
            .skip(30)
            .map(|p| p.slice.len())
            .sum();
        assert!(all <= 60 * step.packet() * 5 / 4, "{step:?}: {all}");
    }
}

/// Every step begins with a whole picture, and one may follow another.
#[test]
fn the_step_changes_with_a_whole_picture() {
    let (high, low) = (
        pictures(VideoStep::High, true, 3),
        pictures(VideoStep::Low, true, 3),
    );
    let mut decoder = Decoder::new();
    for p in high.iter().chain(&low).chain(&high) {
        let back = decoder.decode(p).unwrap();
        assert!([(640, 360), (352, 288)].contains(&(back.width, back.height)));
    }
}

#[test]
fn only_a_whole_picture_starts() {
    let good = pictures(VideoStep::Low, true, 12);
    let mut decoder = Decoder::new();
    assert!(decoder.decode(&good[1]).is_err());
    assert!(decoder.decode(&good[0]).is_ok());
    let cut = Picture {
        whole: None,
        turn: 0,
        slice: Zeroizing::new(good[1].slice[..20].to_vec()),
    };
    // A picture that is refused takes the ones after it along.
    assert!(decoder.decode(&cut).is_err());
    assert!(decoder.decode(&good[1]).is_err());
    assert!(decoder.decode(&good[10]).is_ok());
    assert!(decoder.decode(&good[11]).is_ok());
}

/// Headers of a contact's own never get to the decoder.
#[test]
fn nothing_hides_in_a_picture() {
    let good = pictures(VideoStep::Low, true, 1).remove(0);
    let with = |slice: Vec<u8>, whole| Picture {
        whole,
        turn: 0,
        slice: Zeroizing::new(slice),
    };
    let low = Some(VideoStep::Low);
    let refused = |p: Picture| !known(&p) && Decoder::new().decode(&p).is_err();
    let header = headers(VideoStep::High);
    assert!(refused(with([&good.slice, header].concat(), low)));
    assert!(refused(with([&good.slice, &header[1..]].concat(), low)));
    assert!(refused(with(header[4..].to_vec(), low)));
    assert!(refused(with(good.slice.to_vec(), None)));
    assert!(refused(with(vec![], low)));
    assert!(refused(with(vec![WHOLE; MAX_PICTURE + 1], low)));
    assert!(known(&good));
}

#[test]
fn a_frame_of_another_size_is_refused() {
    let mut encoder = Encoder::new(VideoStep::High, true).unwrap();
    assert!(encoder.encode(&frame(VideoStep::Low, 0), false).is_err());
    let mut short = frame(VideoStep::High, 0);
    short.y.truncate(1000);
    assert!(encoder.encode(&short, false).is_err());
}

#[test]
fn damaged_pictures_do_no_harm() {
    let good = pictures(VideoStep::Low, false, 12);
    let mut seed = 7u64;
    let mut roll = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % n
    };
    for _ in 0..300 {
        let mut decoder = Decoder::new();
        for (n, p) in good.iter().enumerate() {
            let mut p = p.clone();
            if n > 0 || roll(4) == 0 {
                for _ in 0..1 + roll(4) {
                    let at = 1 + roll(p.slice.len() - 1);
                    p.slice[at] ^= 1 << roll(8);
                }
            }
            if decoder.decode(&p).is_err() {
                break;
            }
        }
    }
    let mut decoder = Decoder::new();
    assert!(good.iter().all(|p| decoder.decode(p).is_ok()));
}

#[test]
fn a_camera_picture_is_cut_from_the_middle() {
    // 640 × 480 as phones give it: rows padded, colours interleaved.
    let (width, height, row) = (640, 480, 704);
    let y: Vec<u8> = (0..row * height).map(|i| (i / row / 2) as u8).collect();
    let uv: Vec<u8> = (0..row * height / 2).map(|i| [90, 170][i % 2]).collect();
    let plane = |bytes, point| Plane { bytes, row, point };
    let planes = [plane(&y, 1), plane(&uv, 2), plane(&uv[1..], 2)];
    let high = Frame::of_camera(VideoStep::High, (width, height), planes).unwrap();
    assert_eq!((high.y.len(), high.u.len()), (640 * 360, 320 * 180));
    // 60 rows are left out above.
    assert_eq!((high.y[0], high.y[640 * 359]), (30, 209));
    assert!(high.u.iter().all(|c| *c == 90) && high.v.iter().all(|c| *c == 170));
    let low = Frame::of_camera(VideoStep::Low, (width, height), planes).unwrap();
    assert_eq!((low.y[0], low.y.len()), (0, 352 * 288));
    let short = [plane(&y[..row * 300], 1), planes[1], planes[2]];
    assert!(Frame::of_camera(VideoStep::High, (width, height), short).is_none());
    assert!(Frame::of_camera(VideoStep::High, (0, 0), [plane(&[], 1); 3]).is_none());
}

#[test]
fn colours_are_right() {
    for ((y, u, v), rgb) in [
        ((0, 128, 128), [0, 0, 0]),
        ((255, 128, 128), [255, 255, 255]),
        ((76, 85, 255), [254, 0, 0]),
        ((150, 44, 21), [0, 255, 1]),
        ((29, 255, 107), [0, 0, 254]),
    ] {
        let (y, u, v) = (vec![y; 8], vec![u; 2], vec![v; 2]);
        let (width, height) = (4, 2);
        let f = Frame {
            width,
            height,
            y,
            u,
            v,
        };
        let rgba = f.rgba();
        assert_eq!(rgba.len(), 32);
        assert!(
            rgba.chunks(4).all(|p| p[..3] == rgb && p[3] == 255),
            "{:?}",
            &rgba[..4]
        );
    }
}
