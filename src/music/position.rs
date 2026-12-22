//! Starting a song somewhere in the middle (#51), to carry on where it was after a restart.
//!
//! YouTube sends a stream only about twice as fast as it plays, so reading up to the place takes forever. But its WebM
//! files begin with an index ("Cues") of where each few seconds of sound are. So this fetches the beginning, looks the
//! place up, and puts together a stream of the file's header followed by the file from that place on. The player never
//! knows that anything is missing. Only WebM: the rare AAC files start from the beginning.

use std::io::{Cursor, Error as IoError, ErrorKind, Result as IoResult, SeekFrom};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use poise::serenity_prelude::async_trait;
use poise::serenity_prelude::futures::TryStreamExt;
use poise::serenity_prelude::futures::future::try_join_all;
use reqwest::header::{HeaderMap, RANGE};
use songbird::input::{AsyncAdapterStream, AsyncMediaSource, AudioStream, AudioStreamError, Input, LiveInput};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, ReadBuf};

/// How much of the beginning to fetch: the index of a 1.5-hour song is under 10 kB.
const HEAD: u64 = 512 * 1024;

// The WebM elements that matter here.
const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const TIMESTAMP_SCALE: u32 = 0x002A_D7B1;
const CUES: u32 = 0x1C53_BB6B;
const CUE_POINT: u32 = 0xBB;
const CUE_TIME: u32 = 0xB3;
const CUE_TRACK_POSITIONS: u32 = 0xB7;
const CUE_CLUSTER_POSITION: u32 = 0xF1;
const CLUSTER: u32 = 0x1F43_B675;

/// A number in WebM's variable length: its value and how many bytes it took. `marked` keeps the length bits, as IDs do.
fn number(bytes: &[u8], marked: bool) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 || bytes.len() < len {
        return None;
    }
    let first = if marked {
        u64::from(first)
    } else {
        u64::from(first) & ((1 << (8 - len)) - 1)
    };
    let value = bytes[1..len]
        .iter()
        .fold(first, |value, byte| value << 8 | u64::from(*byte));
    Some((value, len))
}

/// The next element in `bytes`: its ID, where its content starts, and how long that says it is.
fn element(bytes: &[u8]) -> Option<(u32, usize, u64)> {
    let (id, id_len) = number(bytes, true)?;
    let (size, size_len) = number(&bytes[id_len..], false)?;
    Some((u32::try_from(id).ok()?, id_len + size_len, size))
}

/// The elements inside `bytes`, as IDs and contents. Stops at anything cut off.
fn elements(mut bytes: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let (id, start, size) = element(bytes)?;
        let end = start.checked_add(usize::try_from(size).ok()?)?;
        let content = bytes.get(start..end)?;
        bytes = &bytes[end..];
        Some((id, content))
    })
}

fn integer(bytes: &[u8]) -> Option<u64> {
    (bytes.len() <= 8).then(|| bytes.iter().fold(0, |value, byte| value << 8 | u64::from(*byte)))
}

/// What the beginning of a file says.
#[derive(Debug, PartialEq, Eq)]
struct Index {
    /// How long the header is: the sound starts here.
    header: usize,
    /// Where sound is: its time, and its place in the file.
    places: Vec<(Duration, u64)>,
}

impl Index {
    fn read(head: &[u8]) -> Option<Self> {
        let (id, start, size) = element(head)?;
        if id != EBML {
            return None;
        }
        let mut at = start.checked_add(usize::try_from(size).ok()?)?;
        let (id, start, _) = element(head.get(at..)?)?;
        if id != SEGMENT {
            return None;
        }
        at += start;
        let segment = at;

        let mut scale = 1_000_000; // nanoseconds in a tick, unless it says otherwise
        let mut cues: Option<&[u8]> = None;
        loop {
            let (id, start, size) = element(head.get(at..)?)?;
            if id == CLUSTER {
                break;
            }
            let end = at.checked_add(start)?.checked_add(usize::try_from(size).ok()?)?;
            let content = head.get(at + start..end)?;
            match id {
                INFO => {
                    let found = elements(content).find(|(id, _)| *id == TIMESTAMP_SCALE);
                    scale = found.and_then(|(_, n)| integer(n)).unwrap_or(scale);
                }
                CUES => cues = Some(content),
                _ => {}
            }
            at = end;
        }
        let places = elements(cues?)
            .filter(|(id, _)| *id == CUE_POINT)
            .filter_map(|(_, point)| {
                let find = |inside, wanted| {
                    elements(inside)
                        .find(|(id, _)| *id == wanted)
                        .map(|(_, content)| content)
                };
                let time = integer(find(point, CUE_TIME)?)?.checked_mul(scale)?;
                let place = integer(find(find(point, CUE_TRACK_POSITIONS)?, CUE_CLUSTER_POSITION)?)?;
                Some((Duration::from_nanos(time), segment as u64 + place))
            });
        Some(Self {
            header: at,
            places: places.collect(),
        })
    }

    /// The last place at or before `wanted`.
    fn before(&self, wanted: Duration) -> Option<(Duration, u64)> {
        let before = self.places.iter().filter(|(time, _)| *time <= wanted);
        before.max_by_key(|(time, _)| *time).copied()
    }

    /// Where in the file `count` pieces of at least `length` are, spread evenly: their first byte and the one after their
    /// last. Fewer for a short song, whose pieces would overlap.
    fn spread(&self, count: u32, length: Duration) -> Vec<(u64, u64)> {
        let end = self.places.last().map_or(Duration::ZERO, |(time, _)| *time);
        let mut pieces: Vec<(u64, u64)> = Vec::new();
        for i in 0..count {
            // In the middle of each part, so not the very start or end: those fade.
            let Some((time, from)) = self.before(end * (2 * i + 1) / (2 * count)) else {
                continue;
            };
            let after = self.places.iter().find(|(t, _)| *t >= time + length);
            let Some((_, to)) = after.or(self.places.last()).copied() else {
                continue;
            };
            if to > from && pieces.last().is_none_or(|(_, last)| from >= *last) {
                pieces.push((from, to));
            }
        }
        pieces
    }
}

/// The header, then the file from some place on.
struct Joined {
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    header: Cursor<Vec<u8>>,
    /// Where in the file `rest` began.
    from: u64,
    rest: Box<dyn AsyncRead + Send + Sync + Unpin>,
}

async fn fetch(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
    range: String,
) -> Result<reqwest::Response, String> {
    let request = client.get(url).headers(headers.clone()).header(RANGE, range);
    let response = request.send().await.map_err(|e| e.without_url().to_string())?;
    // 206: only the part that was asked for. Anything else would be the whole file, in the wrong place.
    if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
        return Err(format!("HTTP {}", response.status()));
    }
    Ok(response)
}

fn body(response: reqwest::Response) -> Box<dyn AsyncRead + Send + Sync + Unpin> {
    Box::new(tokio_util::io::StreamReader::new(
        response.bytes_stream().map_err(IoError::other),
    ))
}

impl AsyncRead for Joined {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<IoResult<()>> {
        if self.header.position() < self.header.get_ref().len() as u64 {
            return Pin::new(&mut self.header).poll_read(cx, buf);
        }
        Pin::new(&mut self.rest).poll_read(cx, buf)
    }
}

impl AsyncSeek for Joined {
    fn start_seek(self: Pin<&mut Self>, _: SeekFrom) -> IoResult<()> {
        Err(ErrorKind::Unsupported.into())
    }

    fn poll_complete(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<IoResult<u64>> {
        Poll::Ready(Err(ErrorKind::Unsupported.into()))
    }
}

#[async_trait]
impl AsyncMediaSource for Joined {
    fn is_seekable(&self) -> bool {
        false
    }

    async fn byte_len(&self) -> Option<u64> {
        None
    }

    /// After a lost connection: goes on from `offset` in the joined stream.
    async fn try_resume(&mut self, offset: u64) -> Result<Box<dyn AsyncMediaSource>, AudioStreamError> {
        let header = self.header.get_ref().clone();
        let from = self.from + offset.saturating_sub(header.len() as u64);
        let response = fetch(&self.client, &self.url, &self.headers, format!("bytes={from}-"))
            .await
            .map_err(|e| AudioStreamError::Fail(e.into()))?;
        let mut position = Cursor::new(header);
        position.set_position(offset);
        Ok(Box::new(Self {
            client: self.client.clone(),
            url: self.url.clone(),
            headers: self.headers.clone(),
            // What comes next begins at `from`, so a later resume counts from the same header.
            from: self.from,
            header: position,
            rest: body(response),
        }))
    }
}

/// A file's beginning, and what it says.
async fn beginning(client: &reqwest::Client, url: &str, headers: &HeaderMap) -> Result<(Vec<u8>, Index), String> {
    let response = fetch(client, url, headers, format!("bytes=0-{}", HEAD - 1)).await?;
    let mut head = Vec::new();
    let mut beginning = body(response).take(HEAD);
    tokio::time::timeout(Duration::from_secs(10), beginning.read_to_end(&mut head))
        .await
        .map_err(|_| "the beginning took too long".to_owned())?
        .map_err(|e| e.to_string())?;
    let index = Index::read(&head).ok_or("it has no index")?;
    Ok((head, index))
}

/// Short pieces from all over a song, each a small file of its own, to measure how loud it is (`loudness.rs`).
pub async fn pieces(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
    count: u32,
    length: Duration,
) -> Result<Vec<Vec<u8>>, String> {
    let (mut head, index) = beginning(client, url, headers).await?;
    head.truncate(index.header);
    let fetched = index.spread(count, length).into_iter().map(async |(from, to)| {
        let response = fetch(client, url, headers, format!("bytes={from}-{}", to - 1)).await?;
        let sound = response.bytes().await.map_err(|e| e.without_url().to_string())?;
        Ok::<_, String>([head.as_slice(), &sound].concat())
    });
    let pieces: Vec<_> = try_join_all(fetched).await?;
    if pieces.is_empty() {
        return Err("it's too short".to_owned());
    }
    Ok(pieces)
}

/// Opens a song at `wanted`, or up to some seconds before it. Returns the time it really starts at.
pub async fn open(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
    wanted: Duration,
) -> Result<(Input, Duration), String> {
    let (mut head, index) = beginning(client, url, headers).await?;
    let (time, place) = index.before(wanted).ok_or("that place isn't in the index")?;
    let response = fetch(client, url, headers, format!("bytes={place}-")).await?;
    head.truncate(index.header);
    let joined = Joined {
        client: client.clone(),
        url: url.to_owned(),
        headers: headers.clone(),
        header: Cursor::new(head),
        from: place,
        rest: body(response),
    };
    let stream = AsyncAdapterStream::new(Box::new(joined), 64 * 1024);
    let raw = LiveInput::Raw(AudioStream {
        input: Box::new(stream),
    });
    Ok((Input::Live(raw, None), time))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An element, its size written in two bytes.
    fn made(id: u32, content: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
        out.extend((0x4000 | content.len() as u16).to_be_bytes());
        out.extend(content);
        out
    }

    #[test]
    fn pieces_are_spread_over_the_song() {
        let song = |seconds: u64| Index {
            header: 0,
            places: (0..=seconds / 10)
                .map(|n| (Duration::from_secs(n * 10), 1000 + n * 100))
                .collect(),
        };
        let piece = Duration::from_secs(8);
        assert_eq!(song(200).spread(2, piece), [(1500, 1600), (2500, 2600)]);
        let longer = Duration::from_secs(15);
        assert_eq!(song(200).spread(2, longer), [(1500, 1700), (2500, 2700)]);
        let short = song(20).spread(5, piece);
        assert_eq!(short, [(1000, 1100), (1100, 1200)], "none twice");
        assert!(song(0).spread(5, piece).is_empty());
    }

    fn cue(time: u16, place: u32) -> Vec<u8> {
        let position = made(
            CUE_TRACK_POSITIONS,
            &[made(0xF7, &[1]), made(CUE_CLUSTER_POSITION, &place.to_be_bytes())].concat(),
        );
        made(CUE_POINT, &[made(CUE_TIME, &time.to_be_bytes()), position].concat())
    }

    /// The beginning of a file with sound at 0, 10 and 20 s.
    fn file(info: &[u8]) -> Vec<u8> {
        let cues = made(
            CUES,
            &[cue(0, 500), cue(10_000, 160_500), cue(20_000, 320_500)].concat(),
        );
        let mut out = made(EBML, b"webm");
        out.extend(SEGMENT.to_be_bytes());
        out.extend([0x01, 0, 0, 0, 0, 0x10, 0, 0]); // far longer than what's fetched
        out.extend(made(INFO, info));
        out.extend(cues);
        out.extend(made(CLUSTER, &[7; 100]));
        out
    }

    #[test]
    fn reads_the_index_of_a_file() {
        let file = file(&[]);
        let index = Index::read(&file).unwrap();
        assert_eq!(file[index.header..index.header + 4], CLUSTER.to_be_bytes());
        let segment = 4 + 2 + 4 + 4 + 8;
        let seconds = Duration::from_secs;
        assert_eq!(index.places[1], (seconds(10), segment + 160_500));
        assert_eq!(index.before(seconds(9)).unwrap().0, seconds(0));
        assert_eq!(index.before(seconds(10)).unwrap().0, seconds(10));
        assert_eq!(index.before(seconds(5000)).unwrap().0, seconds(20));
    }

    #[test]
    fn a_files_own_time_scale_counts() {
        let half = made(TIMESTAMP_SCALE, &500_000u32.to_be_bytes());
        let index = Index::read(&file(&half)).unwrap();
        assert_eq!(index.places[1].0, Duration::from_secs(5));
    }

    #[test]
    fn anything_else_has_no_index() {
        let file = file(&[]);
        for broken in [
            &file[..60],
            &file[10..],
            b"",
            b"\0\0\0\x18ftypmp42",
            &[0xFF; 64],
            &[0; 64],
        ] {
            assert_eq!(Index::read(broken), None);
        }
    }

    #[tokio::test]
    async fn the_header_comes_first_and_then_the_rest() {
        let mut joined = Joined {
            client: reqwest::Client::new(),
            url: String::new(),
            headers: HeaderMap::new(),
            header: Cursor::new(b"header ".to_vec()),
            from: 100,
            rest: Box::new(Cursor::new(b"sound".to_vec())),
        };
        let mut all = String::new();
        joined.read_to_string(&mut all).await.unwrap();
        assert_eq!(all, "header sound");
    }
}
