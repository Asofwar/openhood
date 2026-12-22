//! One managed photo request owns both the wait and the result. The camera
//! runs on the application's scene worker while other script tasks can run.

use crate::photo_frame::{PhotoProducerV2, PHOTO_BYTES, PHOTO_WAIT_ABORTED, PHOTO_WAIT_EXPIRED};
use crate::saved_native_reader::photo;
use anyhow::Result;
use std::ffi::c_void;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    OnceLock, RwLock,
};

type ResultSink = extern "system" fn(*mut c_void, u64, u64, u32, u32) -> i32;
static SINK: OnceLock<ResultSink> = OnceLock::new();
static PRODUCER: RwLock<Option<PhotoProducerV2>> = RwLock::new(None);

static ABSENT_PHOTOS: AtomicU64 = AtomicU64::new(0);
static MISSED_PHOTOS: AtomicU64 = AtomicU64::new(0);

/// Memories without a picture: of subjects the scripts hid or
/// that left the lot, or with `missed`
/// of subjects whose model OpenHood failed to show.
#[no_mangle]
pub extern "system" fn oh_photos_without_picture_v1(missed: i32) -> u64 {
    let count = if missed == 0 {
        &ABSENT_PHOTOS
    } else {
        &MISSED_PHOTOS
    };
    count.load(Ordering::Relaxed)
}

/// The result sink boxes a ResourceKey on the waiting P/Invoke stack.
pub(crate) fn deliver_key(callback: *mut c_void, caller: u64, key: oh_dbpf::Tgi) -> bool {
    !callback.is_null()
        && SINK.get().is_some_and(|sink| {
            crate::callback::ran(sink(callback, caller, key.instance, key.type_id, key.group))
        })
}

#[no_mangle]
pub extern "system" fn oh_enable_photo_results_v1(sink: Option<ResultSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SINK.set(sink).is_ok()))
}

/// Replace only a detached producer. Detach waits for any active readback.
#[no_mangle]
pub extern "system" fn oh_set_photo_producer_v2(producer: Option<PhotoProducerV2>) -> i32 {
    let Ok(mut active) = PRODUCER.write() else {
        return 0;
    };
    if active.is_some() && producer.is_some() {
        return 0;
    }
    *active = producer;
    1
}

/// The `PHOTO_FAIL` check and the error of a producer status other than 1.
fn producer_refusal(status: i32) -> Refusal {
    let (check, error) = match status {
        PHOTO_WAIT_EXPIRED => (MISSED, "no model of a photo subject arrived in time"),
        PHOTO_WAIT_ABORTED => (
            "wait_aborted",
            "the scene stopped while a photo waited for a model",
        ),
        _ => ("render", "scene could not capture a photo"),
    };
    (check, anyhow::anyhow!(error))
}

/// A refusing check and its error.
type Refusal = (&'static str, anyhow::Error);

fn render(style: u32, lot: u64, subjects: &[u64]) -> Result<Vec<u8>, Refusal> {
    let guard = PRODUCER
        .read()
        .map_err(|_| ("render", anyhow::anyhow!("poisoned photo producer")))?;
    let produce = guard.ok_or_else(|| ("render", anyhow::anyhow!("no saved scene for a photo")))?;
    let mut image = vec![0; PHOTO_BYTES];
    // SAFETY: Both arrays live until the producer returns. The registration
    // read lock keeps the application callback alive for the same interval.
    let status = unsafe {
        produce(
            style,
            lot,
            subjects.as_ptr(),
            subjects.len(),
            image.as_mut_ptr(),
            image.len(),
        )
    };
    if status != 1 {
        return Err(producer_refusal(status));
    }
    Ok(image)
}

/// The original answers an empty key when its photo was not taken, and the
/// scripts then keep no picture. OpenHood gives that answer for subjects the
/// scripts themselves hid or removed, or that left the lot meanwhile. Any other missing picture, such as a
/// visible Sim whose model never came, is work OpenHood failed to do.
const HIDDEN: &str = "hidden";
const LEFT: &str = "left_lot";

/// No model of a visible subject came. The scripts go on without a picture,
/// so this refusal has its own count and does not end an ordinary session as
/// an unsupported native call does. It still invalidates a P01 measurement.
const MISSED: &str = "wait_expired";

fn is_refusal(check: &str) -> bool {
    !matches!(check, HIDDEN | LEFT)
}

/// The count of an outcome that is not an unsupported native call.
fn own_count(check: &str) -> Option<&'static AtomicU64> {
    match check {
        HIDDEN | LEFT => Some(&ABSENT_PHOTOS),
        MISSED => Some(&MISSED_PHOTOS),
        _ => None,
    }
}

/// Names the state of every subject the scene found no model of in time.
fn explain((check, error): Refusal, lot: u64, subjects: &[photo::Subject]) -> Refusal {
    if check != MISSED {
        return (check, error);
    }
    let (cause, states) = photo::absent_subjects(lot, subjects);
    let check = match cause {
        photo::Cause::Ours => MISSED,
        photo::Cause::Hidden => HIDDEN,
        photo::Cause::Left => LEFT,
    };
    (check, error.context(states))
}

/// One `PHOTO_FAIL` line, or `PHOTO_NONE` where the scripts get the original's
/// own answer for no picture: the refusing check, then the request's inputs.
fn photo_fail_line(check: &str, style: u32, subjects: Option<&[u64]>, detail: &str) -> String {
    let subjects = subjects.map_or_else(
        || "invalid".to_owned(),
        |ids| {
            let ids: Vec<_> = ids.iter().map(|id| format!("{id:016X}")).collect();
            format!("[{}]", ids.join(","))
        },
    );
    let result = if is_refusal(check) {
        "PHOTO_FAIL"
    } else {
        "PHOTO_NONE"
    };
    format!(
        "{result} entry=World_CapturePhoto check={check} style={style} subjects={subjects}{detail}"
    )
}

pub(crate) fn request(style: u32, subjects: Option<Option<Vec<u64>>>, callback: *mut c_void) {
    use crate::saved_native_reader::record_unimplemented;
    const IMPORT: &str = "World_CapturePhoto";
    let caller = crate::tasks::oh_task_current();
    let subjects = subjects.map(Option::unwrap_or_default);
    // Names the check and counts a refusal: the script only sees an empty key.
    let refuse = |check: &str, detail: &str| {
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "{}",
            photo_fail_line(check, style, subjects.as_deref(), detail)
        );
        match own_count(check) {
            Some(count) => {
                count.fetch_add(1, Ordering::Relaxed);
            }
            None => record_unimplemented(IMPORT),
        }
    };
    let Some(ids) = subjects.as_deref() else {
        return refuse("subject_array", "");
    };
    let Some(sink) = SINK.get() else {
        return refuse("result_sink", "");
    };
    if callback.is_null() {
        return refuse("null_callback", "");
    }
    if caller == 0 {
        return refuse("no_task", "");
    }
    // The camera scripts may change the active lot while this task waits.
    let lot = crate::display_levels::active_notification().unwrap_or(0);
    let asked = photo::asked(lot, ids);
    // A cancelled task does not own a result. In particular, it must not
    // create a new resource after the corresponding world was detached.
    let Some(picture) = crate::tasks::external(|| render(style, lot, ids)) else {
        return;
    };
    let result = picture
        .map_err(|refusal| explain(refusal, lot, &asked))
        .and_then(|image| crate::photo_resource::store(&image).map_err(|error| ("store", error)));
    let (instance, type_id, group) = match &result {
        Ok(key) => (key.instance, key.type_id, key.group),
        Err(_) => (0, 0, 0),
    };
    // The borrowed delegate is valid only on the resumed P/Invoke stack.
    let delivered = sink(callback, caller, instance, type_id, group);
    match &result {
        Err((check, error)) => refuse(check, &format!(" error=\"{error:#}\"")),
        Ok(_) if delivered != 1 => refuse("deliver", &format!(" status={delivered}")),
        Ok(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "system" fn image(
        style: u32,
        lot: u64,
        subjects: *const u64,
        count: usize,
        out: *mut u8,
        size: usize,
    ) -> i32 {
        if style != 0 || lot != 5 || count != 3 || size != PHOTO_BYTES {
            return 0;
        }
        // SAFETY: render() lends this slice and an independent output buffer.
        let actors = unsafe { std::slice::from_raw_parts(subjects, count) };
        if actors != [u64::MAX, 6, u64::MAX] {
            return 0;
        }
        unsafe { out.write_bytes(42, size) };
        1
    }

    #[test]
    fn a_photo_refusal_line_names_the_check_and_the_inputs() {
        assert_eq!(
            photo_fail_line(
                "render",
                0,
                Some(&[0x880F_00E0_8440_7590, 6]),
                " error=\"x\""
            ),
            "PHOTO_FAIL entry=World_CapturePhoto check=render style=0 \
             subjects=[880F00E084407590,0000000000000006] error=\"x\""
        );
        assert_eq!(
            photo_fail_line("subject_array", 3, None, ""),
            "PHOTO_FAIL entry=World_CapturePhoto check=subject_array style=3 subjects=invalid"
        );
    }

    #[test]
    fn only_a_hidden_subject_gives_no_picture_without_a_refusal() {
        assert!(!is_refusal(HIDDEN) && !is_refusal(LEFT));
        for check in ["wait_expired", "wait_aborted", "render", "store", "deliver"] {
            assert!(is_refusal(check), "{check}");
        }
        assert_eq!(
            photo_fail_line(HIDDEN, 0, Some(&[6]), ""),
            "PHOTO_NONE entry=World_CapturePhoto check=hidden style=0 \
             subjects=[0000000000000006]"
        );
        assert!(std::ptr::eq(own_count(HIDDEN).unwrap(), &ABSENT_PHOTOS));
        assert!(std::ptr::eq(own_count(LEFT).unwrap(), &ABSENT_PHOTOS));
        assert!(std::ptr::eq(own_count(MISSED).unwrap(), &MISSED_PHOTOS));
        for check in ["wait_aborted", "render", "store", "deliver"] {
            assert!(own_count(check).is_none(), "{check}");
        }
        // Without a world nothing proves that the scripts hid the subject.
        let _world = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (check, _) = explain(
            producer_refusal(PHOTO_WAIT_EXPIRED),
            5,
            &photo::asked(5, &[6]),
        );
        assert_eq!(check, "wait_expired");
        let (check, error) = explain(
            producer_refusal(PHOTO_WAIT_ABORTED),
            5,
            &photo::asked(5, &[6]),
        );
        assert_eq!(check, "wait_aborted");
        assert!(!format!("{error:#}").contains("0000000000000006"));
    }

    #[test]
    fn an_ended_wait_is_a_refusal_of_its_own() {
        let check = |status| producer_refusal(status).0;
        assert_eq!(check(PHOTO_WAIT_EXPIRED), "wait_expired");
        assert_eq!(check(PHOTO_WAIT_ABORTED), "wait_aborted");
        assert_eq!(check(0), "render");
        assert_eq!(check(-7), "render");
    }

    #[test]
    fn producer_honors_order_and_cannot_outlive_the_scene() {
        let _world = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert!(render(0, 5, &[]).is_err());
        assert_eq!(oh_set_photo_producer_v2(Some(image)), 1);
        assert_eq!(oh_set_photo_producer_v2(Some(image)), 0);
        let ids = [u64::MAX, 6, u64::MAX];
        assert_eq!(render(0, 5, &ids).unwrap(), vec![42; PHOTO_BYTES]);
        assert!(render(1, 5, &ids).is_err());
        assert!(render(0, 5, &ids[..2]).is_err());
        assert_eq!(oh_set_photo_producer_v2(None), 1);
        assert!(render(0, 5, &ids).is_err());
    }
}
