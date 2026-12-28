use crate::common::fixtures;
use crate::common::media_seek::MockRangeFetcher;

const FIXTURES: [&str; 13] = [
    "small.adts",
    "small.aiff",
    "small.flac",
    "small.flv",
    "small.m4a",
    "small.mp3",
    "small.mp4",
    "small.ogg",
    "small.ts",
    "small.wav",
    "small.webm",
    "small_fmp4.mp4",
    "small_vorbis.ogg",
];

/// Values that parsers handle badly: zero, maximum, and sizes close to a limit.
const EXTREMES: [u8; 6] = [0x00, 0x01, 0x07, 0x7F, 0x80, 0xFF];

/// Pseudo-random numbers, the same at each run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit.max(1) as u64) as usize
    }
}

async fn parse(data: &[u8], probe_len: usize) -> Option<media_seek::ContainerIndex> {
    let fetcher = MockRangeFetcher::new(data.to_vec());
    let probe = &data[..probe_len.min(data.len())];
    media_seek::parse(probe, Some(data.len() as u64), &fetcher).await.ok()
}

/// A damaged file must yield an index or an error: no panic, endless loop or huge allocation.
#[tokio::test]
async fn damaged_files_are_survived() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    for name in FIXTURES {
        let original = fixtures::load_media_bytes(name);
        // The structures to damage are mostly at the start
        let header_len = original.len().min(4096);
        for round in 0..500 {
            let mut data = original.clone();
            for _ in 0..=random.below(3) {
                let start = random.below(header_len);
                let len = [1, 4, 8][random.below(3)];
                let value = EXTREMES[random.below(EXTREMES.len())];
                for byte in data.iter_mut().skip(start).take(len) {
                    *byte = value;
                }
            }
            if round % 5 == 0 {
                data.truncate(random.below(header_len));
            }
            let probe_len = if round % 3 == 0 { 1024 } else { usize::MAX };
            if let Some(index) = parse(&data, probe_len).await {
                index.find_byte_range(0.5, 1.0);
                index.find_byte_range(1e12, 1e13);
            }
        }
    }
}

#[tokio::test]
async fn mp4_box_of_size_zero_ends_the_search() {
    let mut data = b"\0\0\0\x10ftypisom\0\0\0\0".to_vec();
    data.extend(b"\0\0\0\x01mdat\0\0\0\0\0\0\0\0");
    data.extend([0; 64]);
    assert!(parse(&data, usize::MAX).await.is_none());
}

#[tokio::test]
async fn deeply_nested_flv_metadata_is_refused() {
    let mut script = vec![0x02, 0, 10];
    script.extend(b"onMetaData");
    script.extend([0x08, 0, 0, 0, 1, 0, 1, b'a']);
    script.extend([0x0A, 0, 0, 0, 1].repeat(100_000));

    let mut data = b"FLV\x01\x05\0\0\0\x09\0\0\0\0\x12".to_vec();
    data.extend(&(script.len() as u32).to_be_bytes()[1..]);
    data.extend([0; 7]);
    data.extend(script);
    assert!(parse(&data, usize::MAX).await.is_none());
}

/// The offset of a linear index counts from the sound, not from the start of the file.
#[tokio::test]
async fn headers_shift_the_byte_range() {
    let wav = |junk: usize| {
        let mut data = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        data.extend(8000u32.to_le_bytes());
        data.extend(16000u32.to_le_bytes());
        data.extend([2, 0, 16, 0]);
        data.extend(b"JUNK");
        data.extend((junk as u32).to_le_bytes());
        data.extend(vec![0; junk]);
        data.extend(b"data\0\0\0\0");
        data.extend(vec![0; 64000]);
        data
    };
    for junk in [0, 1000] {
        let index = parse(&wav(junk), usize::MAX).await.unwrap();
        let range = index.find_byte_range(1.0, 2.0).unwrap();
        let data_start = 52 + junk as u64;
        assert_eq!(index.init_end_byte, data_start - 1);
        assert_eq!((range.start, range.end), (data_start + 16000, data_start + 31999));
    }
}

#[tokio::test]
async fn large_wav_variants_are_recognized() {
    let original = fixtures::load_media_bytes("small.wav");
    for magic in [b"RF64", b"BW64"] {
        let mut data = original.clone();
        data[..4].copy_from_slice(magic);
        assert!(parse(&data, usize::MAX).await.is_some());
    }
}

/// The tables of a long video are larger than the probe.
#[tokio::test]
async fn mp4_tables_beyond_the_probe_are_fetched() {
    let data = fixtures::load_media_bytes("small.mp4");
    let moov = data.windows(4).position(|name| name == b"moov").unwrap();
    let whole = parse(&data, usize::MAX).await;
    let partial = parse(&data, moov + 200).await;
    let range = |index: Option<media_seek::ContainerIndex>| index.unwrap().find_byte_range(0.0, 100.0).unwrap();
    assert_eq!(range(partial), range(whole));
}
