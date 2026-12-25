use super::*;

/// Something like a voice: a pitch that moves, its harmonics, and pauses.
fn speech(packets: usize) -> Vec<[f32; PACKET]> {
    let mut phase = 0.0f32;
    let mut sample = |n: usize| {
        let t = n as f32 / RATE as f32;
        phase += (140.0 + 40.0 * (t * 3.0).sin()) / RATE as f32;
        let loud = (t * 9.0).sin().max(0.0) * 0.3;
        let tone = |h: usize| (phase * h as f32 * std::f32::consts::TAU).sin() / h as f32;
        loud * (1..12).map(tone).sum::<f32>()
    };
    (0..packets)
        .map(|p| std::array::from_fn(|i| sample(p * PACKET + i)))
        .collect()
}

fn packets(count: usize) -> Vec<[u8; CALL_VOICE]> {
    let mut encoder = Encoder::new().unwrap();
    let sound = speech(count);
    sound.iter().map(|p| encoder.encode(p).unwrap()).collect()
}

/// How alike two sounds are, 1 at most, at the best delay under 30 ms.
fn alike(a: &[f32], b: &[f32]) -> f32 {
    let at = |lag: usize| {
        let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
        for (x, y) in a.iter().zip(&b[lag..]).step_by(7) {
            (ab, aa, bb) = (ab + x * y, aa + x * x, bb + y * y);
        }
        ab / (aa * bb).sqrt()
    };
    (0..1440).map(at).fold(0.0, f32::max)
}

#[test]
fn a_voice_comes_back() {
    let sound = speech(50);
    let mut decoder = Decoder::new().unwrap();
    let back: Vec<f32> = (packets(50).iter())
        .flat_map(|p| decoder.decode(p).unwrap())
        .collect();
    let like = alike(&sound.concat(), &back);
    assert!(like > 0.8, "{like}");
}

/// `encode` refuses another size, so silence and noise only have to pass;
/// and every kind of frame it makes is one `Decoder` takes.
#[test]
fn whatever_is_said_has_one_size_and_a_known_kind() {
    let mut encoder = Encoder::new().unwrap();
    let mut seed = 7u32;
    let mut noise = |loud: f32| {
        std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed as f32 / u32::MAX as f32 - 0.5) * 2.0 * loud
        })
    };
    let mut sound = vec![[0.0; PACKET]; 40];
    sound.extend((0..60).map(|n| noise(n as f32 / 60.0)));
    sound.extend([[1.0; PACKET], [-1.0; PACKET], [f32::NAN; PACKET]]);
    sound.extend(speech(40));
    for p in &sound {
        let voice = encoder.encode(p).unwrap();
        assert!(voice.chunks(FRAME_BYTES).all(|f| KINDS.contains(&f[0])));
    }
}

#[test]
fn damaged_packets_do_no_harm() {
    let good = packets(30);
    let mut decoder = Decoder::new().unwrap();
    let mut seed = 7u64;
    let mut roll = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize % n
    };
    for n in 0..1500 {
        let mut p = good[roll(good.len())];
        for _ in 0..1 + roll(40) {
            p[roll(CALL_VOICE)] = roll(256) as u8;
        }
        if n % 2 == 0 {
            // Past the check of the kind.
            p[0] = KINDS[roll(2)];
            p[FRAME_BYTES] = KINDS[roll(2)];
            p[2 * FRAME_BYTES] = KINDS[roll(2)];
        }
        if let Ok(sound) = decoder.decode(&p) {
            assert!(sound.iter().all(|s| (-1.0..=1.0).contains(s)));
        }
    }
    assert!(decoder.decode(&[0; CALL_VOICE]).is_err());
    // It still works after all that.
    assert!(good.iter().all(|p| decoder.decode(p).is_ok()));
}

/// It names more redundancy bytes than it has: opus-decoder 0.1.1 panicked,
/// ours in vendor/ must not, so this goes around `catch_unwind`.
#[test]
fn a_frame_shorter_than_it_says_is_an_error() {
    let frame = [
        104, 47, 11, 83, 13, 173, 178, 95, 211, 128, 209, 162, 75, 77, 137, 50, 240, 139, 90, 206,
        219, 24, 2, 202, 109, 49, 35, 61, 31, 119, 199, 134, 73, 181, 28, 222, 149, 226, 181, 158,
        137, 36, 70, 64, 46, 26, 76, 16, 102, 32, 188, 53, 113, 121, 67, 255, 70, 196, 247, 132,
    ];
    let mut decoder = Decoder::new().unwrap();
    let mut out = [0.0; FRAME];
    assert!(decoder.0.decode_float(&frame, &mut out, false).is_err());
}

#[test]
fn the_player_waits_a_little_and_never_long() {
    let good = packets(30);
    let quiet = |p: [f32; PACKET]| p.iter().all(|s| *s == 0.0);
    let mut player = Player::new().unwrap();
    player.push(good[0]);
    assert!(quiet(player.pull()));
    player.push(good[1]);
    player.pull();
    player.pull();
    assert!(player.waiting.is_empty());
    assert!(quiet(player.pull()));
    // After a stall all of it comes at once: only the newest is played.
    good.iter().for_each(|p| player.push(*p));
    assert!(player.waiting.len() <= MOST);
    assert_eq!(player.waiting.back(), good.last());
    // One late packet stops it, two start it again.
    let mut player = Player::new().unwrap();
    for n in 0..3 {
        good[n * 2..n * 2 + 2].iter().for_each(|p| player.push(*p));
        player.pull();
        player.pull();
        assert!(quiet(player.pull()));
    }
}
