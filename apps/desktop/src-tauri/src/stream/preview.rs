//! Your own stream in your own viewer's window (ADR-0112): the pictures that go to the encoder,
//! at the size the stream goes at, handed over here without a connection. Only while someone
//! looks: a copy of each picture costs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use livekit::webrtc::prelude::I420Buffer;
use livekit::webrtc::video_frame::VideoBuffer;
use tokio::sync::Notify;

/// The newest picture of a stream for its own viewer, and whether the stream is over.
#[derive(Default)]
pub struct Preview {
    /// Only the newest: a late one is never drawn.
    picture: Mutex<Option<I420Buffer>>,
    ended: AtomicBool,
    /// Someone looks; until then nothing is copied.
    wanted: AtomicBool,
    came: Notify,
}

/// What the viewer gets next.
pub enum Next {
    Picture(I420Buffer),
    Ended,
}

impl Preview {
    /// From the stream's thread: a picture just sent, copied if someone looks.
    pub fn offer(&self, picture: &I420Buffer) {
        if !self.wanted.load(Ordering::Relaxed) {
            return;
        }
        let copy = copy_of(picture);
        *self.picture.lock().unwrap_or_else(PoisonError::into_inner) = Some(copy);
        self.came.notify_one();
    }

    /// The stream is over: whoever looks hears so once.
    pub fn end(&self) {
        self.ended.store(true, Ordering::Relaxed);
        self.came.notify_one();
    }

    /// Whether someone looks.
    pub fn want(&self, wanted: bool) {
        self.wanted.store(wanted, Ordering::Relaxed);
    }

    /// The next picture, or that the stream is over (then nothing more comes).
    pub async fn next(&self) -> Next {
        loop {
            // Asked for before looking: a picture that comes in between still wakes it.
            let came = self.came.notified();
            if let Some(picture) = self
                .picture
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                return Next::Picture(picture);
            }
            if self.ended.load(Ordering::Relaxed) {
                return Next::Ended;
            }
            came.await;
        }
    }
}

/// A copy of `picture`, row by row: the two may have rows of different lengths.
fn copy_of(picture: &I420Buffer) -> I420Buffer {
    let (width, height) = (picture.width(), picture.height());
    let half = (width.div_ceil(2), height.div_ceil(2));
    let mut copy = I420Buffer::new(width, height);
    let sources = <[&[u8]; 3]>::from(picture.data());
    let source_strides = <[u32; 3]>::from(picture.strides());
    let target_strides = <[u32; 3]>::from(copy.strides());
    let targets = <[&mut [u8]; 3]>::from(copy.data_mut());
    let sizes = [(width, height), half, half];
    for (plane, target) in targets.into_iter().enumerate() {
        let (to_stride, from_stride) = (
            target_strides[plane] as usize,
            source_strides[plane] as usize,
        );
        let (w, h) = (sizes[plane].0 as usize, sizes[plane].1 as usize);
        for row in 0..h {
            target[row * to_stride..row * to_stride + w]
                .copy_from_slice(&sources[plane][row * from_stride..row * from_stride + w]);
        }
    }
    copy
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> I420Buffer {
        I420Buffer::new(width, height)
    }

    #[test]
    fn a_copy_is_the_same_picture() {
        let mut original = picture(6, 4);
        let (y, u, v) = original.data_mut();
        for (i, b) in y.iter_mut().enumerate() {
            *b = i as u8;
        }
        u.fill(7);
        v.fill(9);
        let copy = copy_of(&original);
        assert_eq!(copy.data(), original.data());
    }

    #[test]
    fn nothing_is_copied_while_nobody_looks() {
        let preview = Preview::default();
        preview.offer(&picture(64, 36));
        assert!(preview.picture.lock().unwrap().is_none());
    }

    #[test]
    fn the_newest_picture_comes_then_the_end() {
        tauri::async_runtime::block_on(async {
            let preview = Preview::default();
            preview.want(true);
            preview.offer(&picture(64, 36));
            preview.offer(&picture(128, 72));
            match preview.next().await {
                Next::Picture(p) => assert_eq!((p.width(), p.height()), (128, 72)),
                Next::Ended => panic!("a picture first"),
            }
            preview.end();
            assert!(matches!(preview.next().await, Next::Ended));
        });
    }

    #[test]
    fn a_picture_wakes_whoever_waits() {
        tauri::async_runtime::block_on(async {
            let preview = std::sync::Arc::new(Preview::default());
            preview.want(true);
            let giver = std::sync::Arc::clone(&preview);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                giver.offer(&picture(64, 36));
            });
            let next = tokio::time::timeout(std::time::Duration::from_secs(2), preview.next());
            assert!(matches!(next.await, Ok(Next::Picture(_))));
        });
    }
}
