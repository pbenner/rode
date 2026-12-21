use super::*;
use std::{borrow::Cow, sync::atomic::AtomicUsize};

fn fixture(repeat: Option<gif::Repeat>) -> Vec<u8> {
    let mut bytes = vec![];
    {
        let mut encoder = gif::Encoder::new(
            &mut bytes,
            2,
            1,
            &[255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0],
        )
        .unwrap();
        if let Some(repeat) = repeat {
            encoder.set_repeat(repeat).unwrap();
        }
        for (left, indices, dispose, delay) in [
            (0, vec![0, 0], gif::DisposalMethod::Keep, 10),
            (1, vec![1], gif::DisposalMethod::Previous, 20),
            (0, vec![2], gif::DisposalMethod::Background, 30),
            (1, vec![1], gif::DisposalMethod::Keep, 0),
        ] {
            encoder
                .write_frame(&gif::Frame {
                    left,
                    width: indices.len() as u16,
                    height: 1,
                    buffer: Cow::Owned(indices),
                    dispose,
                    delay,
                    transparent: Some(3),
                    ..Default::default()
                })
                .unwrap();
        }
    }
    bytes
}
fn colors(frame: &Frame) -> Vec<[u8; 4]> {
    frame
        .pixels
        .pixels
        .iter()
        .map(|pixel| pixel.to_array())
        .collect()
}
fn finish(worker: Worker) {
    let Worker {
        requests,
        replies,
        _thread,
    } = worker;
    drop((requests, replies));
    _thread.join().unwrap();
}

#[test]
fn gif_disposal_transparency_timing_and_repeat_counts_are_preserved() {
    for (repeat, plays) in [
        (None, Some(1)),
        (Some(gif::Repeat::Finite(1)), Some(2)),
        (Some(gif::Repeat::Infinite), None),
    ] {
        let bytes = fixture(repeat);
        let budget = Arc::new(Budget::default());
        // The byte signature, not the extension, selects animated GIF decoding.
        let preview = super::super::decode_bytes(&bytes, "wrong.png", &budget, 4096).unwrap();
        let source = preview.animation.as_ref().unwrap().clone();
        assert_eq!(source.plays, plays);
        assert_eq!(source.first_delay, Duration::from_millis(100));
        let mut reader = Reader::new(source.clone()).unwrap();
        let expected = [
            (vec![[255, 0, 0, 255], [0, 255, 0, 255]], 200),
            (vec![[0, 0, 255, 255], [255, 0, 0, 255]], 300),
            (vec![[0, 0, 0, 0], [0, 255, 0, 255]], 100),
        ];
        for (index, (pixels, millis)) in expected.into_iter().enumerate() {
            let frame = reader.next(false).unwrap().unwrap();
            assert_eq!(colors(&frame), pixels);
            assert_eq!(frame.index, index as u64 + 1);
            assert_eq!(frame.delay, Duration::from_millis(millis));
        }
        if plays == Some(1) {
            assert!(reader.next(false).unwrap().is_none());
        } else {
            let frame = reader.next(false).unwrap().unwrap();
            assert_eq!(frame.index, 0);
            assert_eq!(colors(&frame), vec![[255, 0, 0, 255]; 2]);
            if plays == Some(2) {
                for _ in 0..3 {
                    reader.next(false).unwrap().unwrap();
                }
                assert!(reader.next(false).unwrap().is_none());
            }
        }
        let frame = reader.next(true).unwrap().unwrap();
        assert_eq!(frame.index, 0);
        assert_eq!(colors(&frame), vec![[255, 0, 0, 255]; 2]);
        drop((frame, reader, source, preview));
        assert_eq!(budget.used(), 0);
    }
}

#[test]
fn animation_retention_is_constant_across_many_loops_and_cloned_posters() {
    let bytes = fixture(Some(gif::Repeat::Infinite));
    let budget = Arc::new(Budget::default());
    let preview = super::super::decode_bytes(&bytes, "clip.gif", &budget, 1).unwrap();
    let clone = preview.clone();
    assert_eq!(budget.used(), bytes.len() + 4);
    let mut reader = Reader::new(preview.animation.as_ref().unwrap().clone()).unwrap();
    for _ in 0..1000 {
        let frame = reader.next(false).unwrap().unwrap();
        assert_eq!(frame.pixels.size, [1, 1]);
        assert_eq!(budget.used(), bytes.len() + 4 + 3 * 8 + 4);
    }
    drop((reader, preview));
    assert_eq!(budget.used(), bytes.len() + 4);
    drop(clone);
    assert_eq!(budget.used(), 0);
}

#[test]
fn idle_worker_decodes_only_requested_frames_and_releases_its_workspace() {
    let bytes = fixture(Some(gif::Repeat::Infinite));
    let budget = Arc::new(Budget::default());
    let preview = super::super::decode_bytes(&bytes, "clip.gif", &budget, 4096).unwrap();
    let initial = budget.used();
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = wakes.clone();
    let worker = preview
        .animation
        .as_ref()
        .unwrap()
        .start(Arc::new(move || {
            count.fetch_add(1, Ordering::AcqRel);
        }))
        .unwrap();
    // No command means no decoder allocation or timer, regardless of thread scheduling.
    assert_eq!(budget.used(), initial);
    assert_eq!(wakes.load(Ordering::Acquire), 0);
    worker.request(false).unwrap();
    let frame = worker
        .replies
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(frame.index, 1);
    drop(frame);
    worker.request(true).unwrap();
    let frame = worker
        .replies
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(frame.index, 0);
    drop(frame);
    finish(worker);
    assert_eq!(wakes.load(Ordering::Acquire), 2);
    assert_eq!(budget.used(), initial);
    drop(preview);
    assert_eq!(budget.used(), 0);
}

#[test]
fn a_corrupt_later_frame_reports_an_error_and_releases_the_decoder() {
    let mut bytes = fixture(None);
    bytes.truncate(bytes.len() - 5);
    let budget = Arc::new(Budget::default());
    let preview = super::super::decode_bytes(&bytes, "clip.gif", &budget, 4096).unwrap();
    let initial = budget.used();
    let worker = preview
        .animation
        .as_ref()
        .unwrap()
        .start(Arc::new(|| {}))
        .unwrap();
    for index in 1..=2 {
        worker.request(false).unwrap();
        let frame = worker
            .replies
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(frame.index, index);
    }
    worker.request(false).unwrap();
    assert!(
        worker
            .replies
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .is_err()
    );
    finish(worker);
    assert_eq!(budget.used(), initial);
    drop(preview);
    assert_eq!(budget.used(), 0);
}

#[test]
fn insufficient_animation_memory_preserves_the_poster_and_can_be_retried() {
    let budget = Arc::new(Budget::default());
    let preview = super::super::decode_bytes(&fixture(None), "clip.gif", &budget, 4096).unwrap();
    let held = budget.reserve(MAX_RETAINED - 8).unwrap();
    let initial = budget.used();
    let worker = preview
        .animation
        .as_ref()
        .unwrap()
        .start(Arc::new(|| {}))
        .unwrap();
    worker.request(false).unwrap();
    let result = worker.replies.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(result, Err(error) if error.contains("Preview memory limit")));
    finish(worker);
    assert_eq!(preview.pixels.pixels[0], eframe::egui::Color32::RED);
    assert_eq!(budget.used(), initial);
    drop(held);
    let reader = Reader::new(preview.animation.as_ref().unwrap().clone()).unwrap();
    drop((reader, preview));
    assert_eq!(budget.used(), 0);
}
