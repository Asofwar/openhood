//! One managed photo request owns both the wait and the result. The camera
//! runs on the application's scene worker while other script tasks can run.

use crate::photo_frame::{PhotoProducerV1, PHOTO_BYTES, PHOTO_WAIT_ABORTED, PHOTO_WAIT_EXPIRED};
use anyhow::Result;
use std::ffi::c_void;
use std::sync::{OnceLock, RwLock};

type ResultSink = extern "system" fn(*mut c_void, u64, u64, u32, u32) -> i32;
static SINK: OnceLock<ResultSink> = OnceLock::new();
static PRODUCER: RwLock<Option<PhotoProducerV1>> = RwLock::new(None);

/// The result sink boxes a ResourceKey on the waiting P/Invoke stack.
pub(crate) fn deliver_key(callback: *mut c_void, caller: u64, key: oh_dbpf::Tgi) -> bool {
    !callback.is_null()
        && SINK
            .get()
            .is_some_and(|sink| sink(callback, caller, key.instance, key.type_id, key.group) == 1)
}

#[no_mangle]
pub extern "system" fn oh_enable_photo_results_v1(sink: Option<ResultSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SINK.set(sink).is_ok()))
}

/// Replace only a detached producer. Detach waits for any active readback.
#[no_mangle]
pub extern "system" fn oh_set_photo_producer_v1(producer: Option<PhotoProducerV1>) -> i32 {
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
        PHOTO_WAIT_EXPIRED => (
            "wait_expired",
            "no model of a photo subject arrived in time",
        ),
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

fn render(style: u32, subjects: &[u64]) -> Result<Vec<u8>, Refusal> {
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
/// scripts then keep no picture. That is the answer for a subject that got no
/// model in time; every other failed check is work OpenHood does not do.
fn is_refusal(check: &str) -> bool {
    check != "wait_expired"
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
        if is_refusal(check) {
            record_unimplemented(IMPORT);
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
    // A cancelled task does not own a result. In particular, it must not
    // create a new resource after the corresponding world was detached.
    let Some(photo) = crate::tasks::external(|| render(style, ids)) else {
        return;
    };
    let result = photo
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
        subjects: *const u64,
        count: usize,
        out: *mut u8,
        size: usize,
    ) -> i32 {
        if style != 0 || count != 3 || size != PHOTO_BYTES {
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
    fn a_subject_that_never_got_a_model_gives_no_picture_and_no_refusal() {
        assert!(!is_refusal(producer_refusal(PHOTO_WAIT_EXPIRED).0));
        for status in [PHOTO_WAIT_ABORTED, 0, -7] {
            assert!(is_refusal(producer_refusal(status).0));
        }
        assert!(is_refusal("store") && is_refusal("deliver") && is_refusal("no_task"));
        assert_eq!(
            photo_fail_line("wait_expired", 0, Some(&[6]), ""),
            "PHOTO_NONE entry=World_CapturePhoto check=wait_expired style=0 \
             subjects=[0000000000000006]"
        );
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
        let _world = crate::saved_native_reader::TEST_WORLD.lock().unwrap();
        assert!(render(0, &[]).is_err());
        assert_eq!(oh_set_photo_producer_v1(Some(image)), 1);
        assert_eq!(oh_set_photo_producer_v1(Some(image)), 0);
        let ids = [u64::MAX, 6, u64::MAX];
        assert_eq!(render(0, &ids).unwrap(), vec![42; PHOTO_BYTES]);
        assert!(render(1, &ids).is_err());
        assert!(render(0, &ids[..2]).is_err());
        assert_eq!(oh_set_photo_producer_v1(None), 1);
        assert!(render(0, &ids).is_err());
    }
}
