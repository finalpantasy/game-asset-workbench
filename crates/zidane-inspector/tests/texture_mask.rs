use image::{GrayImage, ImageBuffer, Luma, Rgba, RgbaImage};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};

fn check(dir: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gaw"))
        .current_dir(dir)
        .env_remove("GAW_PROJECT")
        .args([
            "textures",
            "check",
            "before.png",
            "after.png",
            "--mask",
            "mask.png",
            "--json",
        ])
        .args(extra)
        .output()
        .unwrap()
}

fn images(dir: &Path) -> RgbaImage {
    let before = RgbaImage::from_pixel(4, 3, Rgba([36, 76, 110, 255]));
    before.save(dir.join("before.png")).unwrap();
    let mut mask = GrayImage::new(4, 3);
    mask.put_pixel(1, 0, Luma([255]));
    mask.put_pixel(2, 1, Luma([12]));
    mask.save(dir.join("mask.png")).unwrap();
    before
}

fn receipt(result: &Output) -> Value {
    serde_json::from_slice(&result.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&result.stderr)))
}

#[test]
fn allows_paint_on_both_full_and_partial_mask_pixels() {
    let dir = tempfile::tempdir().unwrap();
    let mut after = images(dir.path());
    for (x, y) in [(1, 0), (2, 1)] {
        after.get_pixel_mut(x, y)[0] = 105;
    }
    after.save(dir.path().join("after.png")).unwrap();
    let result = check(dir.path(), &["--require-change"]);
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let report = receipt(&result);
    assert_eq!(report["changed_inside_mask"], 2);
    assert_eq!(report["changed_outside_mask"]["pixels"], 0);
    assert!(report["changed_outside_mask"]["bbox"].is_null());
    assert_eq!(report["alpha_changes"]["pixels"], 0);
}

#[test]
fn locates_stray_paint_and_rejects_alpha_changes_even_inside_the_mask() {
    let dir = tempfile::tempdir().unwrap();
    let mut after = images(dir.path());
    after.get_pixel_mut(1, 0)[3] = 150;
    after.get_pixel_mut(0, 1)[1] = 40;
    after.get_pixel_mut(3, 2)[3] = 192;
    after.save(dir.path().join("after.png")).unwrap();

    let result = check(dir.path(), &[]);
    let report = receipt(&result);
    assert_eq!(result.status.code(), Some(2));
    assert_eq!(
        report["violations"],
        serde_json::json!(["outside_mask", "alpha"])
    );
    assert_eq!(
        report["changed_outside_mask"],
        serde_json::json!({"pixels": 2, "bbox": [0, 1, 4, 3]})
    );
    assert_eq!(
        report["alpha_changes"],
        serde_json::json!({"pixels": 2, "bbox": [1, 0, 4, 3]})
    );

    let result = check(dir.path(), &["--allow-alpha"]);
    assert_eq!(result.status.code(), Some(2));
    assert_eq!(
        receipt(&result)["violations"],
        serde_json::json!(["outside_mask"])
    );

    let before = image::open(dir.path().join("before.png"))
        .unwrap()
        .to_rgba8();
    after.put_pixel(0, 1, *before.get_pixel(0, 1));
    after.put_pixel(3, 2, *before.get_pixel(3, 2));
    after.save(dir.path().join("after.png")).unwrap();
    assert_eq!(check(dir.path(), &[]).status.code(), Some(2));
    assert!(check(dir.path(), &["--allow-alpha"]).status.success());
}

#[test]
fn distinguishes_no_change_and_unusable_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let before = images(dir.path());
    before.save(dir.path().join("after.png")).unwrap();
    assert!(check(dir.path(), &[]).status.success());
    let no_op = check(dir.path(), &["--require-change"]);
    assert_eq!(no_op.status.code(), Some(2));
    assert_eq!(
        receipt(&no_op)["violations"],
        serde_json::json!(["no_change"])
    );
    GrayImage::new(2, 2)
        .save(dir.path().join("mask.png"))
        .unwrap();
    let mismatch = check(dir.path(), &[]);
    assert_eq!(mismatch.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("dimensions"));
    RgbaImage::new(4, 3)
        .save(dir.path().join("mask.png"))
        .unwrap();
    let invalid_mask = check(dir.path(), &[]);
    assert_eq!(invalid_mask.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&invalid_mask.stderr).contains("8-bit grayscale"));
}

#[test]
fn retains_sixteen_bit_channel_changes_and_promotes_equivalent_eight_bit_values() {
    let dir = tempfile::tempdir().unwrap();
    images(dir.path());
    let mut after = ImageBuffer::from_pixel(4, 3, Rgba([36u16 * 257, 76 * 257, 110 * 257, 65535]));
    after.save(dir.path().join("after.png")).unwrap();
    let equivalent = check(dir.path(), &["--require-change"]);
    assert_eq!(equivalent.status.code(), Some(2));
    assert_eq!(
        receipt(&equivalent)["violations"],
        serde_json::json!(["no_change"])
    );

    after.get_pixel_mut(0, 0)[0] += 1;
    after.get_pixel_mut(2, 1)[3] -= 1;
    after.save(dir.path().join("after.png")).unwrap();
    let result = check(dir.path(), &[]);
    assert_eq!(result.status.code(), Some(2));
    let report = receipt(&result);
    assert_eq!(report["changed_inside_mask"], 1);
    assert_eq!(
        report["changed_outside_mask"]["bbox"],
        serde_json::json!([0, 0, 1, 1])
    );
    assert_eq!(
        report["alpha_changes"]["bbox"],
        serde_json::json!([2, 1, 3, 2])
    );
}
