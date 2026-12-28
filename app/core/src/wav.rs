pub const HEADER: usize = 44;

/// The start of a WAV file with this many samples: one channel, 16 bits each.
pub fn header(samples: usize, rate: usize) -> [u8; HEADER] {
    let (rate, size) = (rate as u32, samples as u32 * 2);
    let mut header = [0; HEADER];
    let parts: [&[u8]; 9] = [
        b"RIFF",
        &(size + 36).to_le_bytes(),
        b"WAVEfmt \x10\0\0\0",
        b"\x01\0\x01\0", // PCM, mono
        &rate.to_le_bytes(),
        &(rate * 2).to_le_bytes(),
        b"\x02\0\x10\0", // bytes and bits of a sample
        b"data",
        &size.to_le_bytes(),
    ];
    let all = parts.into_iter().flatten();
    header
        .iter_mut()
        .zip(all)
        .for_each(|(to, from)| *to = *from);
    header
}

pub fn samples(sound: &[f32]) -> impl Iterator<Item = u8> {
    sound
        .iter()
        .flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
}
