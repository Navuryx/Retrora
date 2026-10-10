//! The build's own sounds. A cooked 1.8.1 `SoundWave` keeps its audio as an Ogg Vorbis stream (format "OGG"), inline in
//! the `.uexp` for short sounds and in the `.ubulk` for long ones. Browsers decode Ogg Vorbis themselves, so the page
//! only needs the stream's exact bytes.

/// The Ogg stream in a SoundWave's files: from its first page to its end-of-stream page.
pub fn ogg_stream(uexp: &[u8], ubulk: &[u8]) -> Option<Vec<u8>> {
    [ubulk, uexp].into_iter().find_map(stream_in)
}

fn stream_in(data: &[u8]) -> Option<Vec<u8>> {
    let start = data.windows(4).position(|w| w == b"OggS")?;
    let mut at = start;
    loop {
        let header = data.get(at..at + 27)?;
        if &header[..4] != b"OggS" {
            return None;
        }
        let flags = header[5];
        let segments = header[26] as usize;
        let table = data.get(at + 27..at + 27 + segments)?;
        let body: usize = table.iter().map(|&s| s as usize).sum();
        let end = at + 27 + segments + body;
        if end > data.len() {
            return None;
        }
        at = end;
        if flags & 0x04 != 0 {
            return Some(data[start..at].to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One Ogg page: `flags` (4 ends the stream) and a body of `len` bytes.
    fn page(flags: u8, len: u8) -> Vec<u8> {
        let mut p = b"OggS".to_vec();
        p.push(0);
        p.push(flags);
        p.extend_from_slice(&[0; 20]);
        p.push(1);
        p.push(len);
        p.extend(std::iter::repeat(7u8).take(len as usize));
        p
    }

    #[test]
    fn the_stream_runs_from_its_first_page_to_its_last() {
        let stream = [page(2, 10), page(0, 30), page(4, 5)].concat();
        let uexp = [b"properties before".to_vec(), stream.clone(), b"trailing package bytes".to_vec()].concat();
        assert_eq!(ogg_stream(&uexp, &[]), Some(stream.clone()));
        assert_eq!(ogg_stream(b"no audio here", &stream), Some(stream), "a long sound is in the bulk file");
        let cut = [page(2, 10), page(0, 30)].concat();
        assert_eq!(ogg_stream(&cut, &[]), None, "a stream with no last page is not played");
    }

    #[test]
    fn a_real_ui_sound_is_a_whole_ogg_stream_when_the_paks_are_here() {
        let Some(root) = crate::tests_support::local_paks() else { return };
        let library = crate::tests_support::local_library(&root);
        let path = "/game/sounds/fort_ui_sounds/frontend/counter_start01";
        let uexp = crate::tests_support::file(&library, &root, path, "uexp").unwrap();
        let ubulk = crate::tests_support::file(&library, &root, path, "ubulk").unwrap_or_default();
        let ogg = ogg_stream(&uexp, &ubulk).expect("an Ogg stream");
        assert!(ogg.starts_with(b"OggS") && ogg.len() > 1000);
        assert!(ogg.windows(6).any(|w| w == b"vorbis"), "Vorbis headers");
    }
}
