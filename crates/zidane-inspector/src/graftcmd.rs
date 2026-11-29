//! CLI for the non-destructive part graft and its comparison reports.
use crate::{output, Args};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use wb_core::{
    analysis::Parts,
    glb::Glb,
    graft::{self, Part},
    Model,
};

pub const GRAFT_USAGE: &str = "  gaw graft BASE.glb --part hair --from SRC.glb --out OUT.glb
      Replace a dedicated part mesh, or split stock hair out of its head mesh. The donor is
      in the base's bind space. Rebind to the removed part's weights and preserve the base rig,
      clips, overlays and blink atlas. --base-mesh and --from-mesh select exact mesh names
      (use NAME#N to select a donor primitive). For embedded hair, --locks LOCKS.json selects
      exactly the measured faces. --stock STOCK.glb [--stock-locks LOCKS.json] sources weights
      from the original rig. For other parts pass their mesh name to --part.
      Compare and deform-check run automatically against the base. Reports appear in OUT.glb.graft/.
      --steps N sets deformation samples per clip. A failed deformation check keeps the
      candidate and reports for inspection and returns exit status 1.";

fn named(model: &Model, name: &str) -> Result<usize, String> {
    let ids: Vec<_> = model
        .meshes
        .iter()
        .enumerate()
        .filter(|(_, m)| m.name.eq_ignore_ascii_case(name))
        .map(|(i, _)| i)
        .collect();
    match ids.as_slice() {
        [i] => Ok(*i),
        [] => Err(format!("mesh {name:?} does not exist")),
        _ => Err(format!("more than one mesh is named {name:?}")),
    }
}

pub(crate) fn is_hair(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "hair" | "hair_cards" | "hd_cards" | "hd_locks" | "locks_hd"
    ) || name.to_ascii_lowercase().starts_with("hair_")
}

fn choose_base(
    model: &Model,
    part: &str,
    mesh: Option<&str>,
    locks: Option<&str>,
    args: &Args,
) -> Result<Part, String> {
    if let Some(path) = locks {
        let doc: Value =
            serde_json::from_slice(&fs::read(path).map_err(|e| format!("{path}: {e}"))?)
                .map_err(|e| e.to_string())?;
        if doc["gaw_locks"].as_u64() != Some(1) {
            return Err("expected gaw locks schema 1".into());
        }
        let measured = doc["mesh_name"]
            .as_str()
            .ok_or("locks.json has no mesh_name")?;
        let i = named(model, mesh.unwrap_or(measured))?;
        if model.meshes[i].name != measured
            || doc["mesh_tris"].as_u64() != Some(model.meshes[i].tris.len() as u64)
        {
            return Err(format!(
                "locks.json does not match the topology of mesh {measured}"
            ));
        }
        let triangles = doc["hair_tris"]
            .as_array()
            .ok_or("locks.json has no hair_tris")?
            .iter()
            .map(|v| {
                v.as_u64()
                    .and_then(|i| usize::try_from(i).ok())
                    .ok_or("invalid hair triangle in locks.json")
            })
            .collect::<Result<_, _>>()?;
        return Ok(Part {
            mesh: i,
            triangles: Some(triangles),
        });
    }
    if let Some(mesh) = mesh.or((part != "hair").then_some(part)) {
        return Ok(Part {
            mesh: named(model, mesh)?,
            triangles: None,
        });
    }
    let dedicated: Vec<_> = model
        .meshes
        .iter()
        .enumerate()
        .filter(|(i, m)| {
            is_hair(&m.name) || (m.name == "mesh2" && model.atlas_name(*i).starts_with("98_2"))
        })
        .map(|(i, _)| i)
        .collect();
    if let [mesh] = dedicated.as_slice() {
        return Ok(Part {
            mesh: *mesh,
            triangles: None,
        });
    }
    if dedicated.len() > 1 {
        return Err("several hair meshes found; choose one with --base-mesh".into());
    }
    let zidane = model
        .glb
        .list("nodes")
        .iter()
        .any(|n| n["extras"]["ff9_geo"].as_str() == Some("GEO_MAIN_F0_ZDN"));
    if zidane || args.opt("--parts").is_some() {
        if let Ok(parts) = Parts::load(&args.parts_dir()) {
            let id = parts
                .id_by_name("hair")
                .ok_or("the parts kit has no hair part")?;
            let head = named(model, "mesh1")?;
            let faces: Vec<_> = parts
                .triangle_parts(model, head)
                .iter()
                .enumerate()
                .filter_map(|(i, &p)| (p == id).then_some(i))
                .collect();
            if !faces.is_empty() {
                return Ok(Part {
                    mesh: head,
                    triangles: Some(faces),
                });
            }
        }
    }
    Err("cannot identify base hair; use --base-mesh for a dedicated hair mesh or --locks for embedded hair".into())
}

fn choose_donor(donor: &Glb, part: &str, name: Option<&str>) -> Result<(usize, usize), String> {
    let mut chosen = Vec::new();
    for (i, m) in donor.list("meshes").iter().enumerate() {
        let fallback = format!("mesh{i}");
        let mesh = m["name"].as_str().unwrap_or(&fallback);
        let count = m["primitives"].as_array().map_or(0, Vec::len);
        for p in 0..count {
            let matches = if let Some(n) = name {
                (count == 1 && mesh.eq_ignore_ascii_case(n))
                    || format!("{mesh}#{p}").eq_ignore_ascii_case(n)
            } else if part != "hair" {
                count == 1 && mesh.eq_ignore_ascii_case(part)
            } else {
                count == 1 && (is_hair(mesh) || mesh == "mesh2")
            };
            if matches {
                chosen.push((i, p));
            }
        }
    }
    if let [item] = chosen.as_slice() {
        return Ok(*item);
    }
    if chosen.is_empty()
        && name.is_none()
        && donor.list("meshes").len() == 1
        && donor.list("meshes")[0]["primitives"]
            .as_array()
            .is_some_and(|p| p.len() == 1)
    {
        return Ok((0, 0));
    }
    Err("cannot identify one donor primitive; use --from-mesh NAME or --from-mesh NAME#N".into())
}

pub fn run(args: &Args) -> Result<u8, String> {
    let valued = [
        "--part",
        "--from",
        "--out",
        "--base-mesh",
        "--from-mesh",
        "--locks",
        "--stock",
        "--stock-locks",
        "--parts",
        "--steps",
    ];
    let mut words = args.0.iter();
    let base = words
        .next()
        .filter(|s| !s.starts_with('-'))
        .ok_or(GRAFT_USAGE)?;
    let mut seen = std::collections::HashSet::new();
    while let Some(flag) = words.next() {
        if !valued.contains(&flag.as_str()) {
            return Err(format!("unknown graft option {flag}"));
        }
        if !seen.insert(flag) {
            return Err(format!("use one {flag}"));
        }
        words
            .next()
            .filter(|v| !v.starts_with("--"))
            .ok_or_else(|| format!("{flag} requires a value"))?;
    }
    let base_path = Path::new(base);
    let part = args.opt("--part").ok_or(GRAFT_USAGE)?.to_ascii_lowercase();
    let source = args.opt("--from").ok_or(GRAFT_USAGE)?;
    let project = crate::project::get();
    let out = project.check_new_glb(Path::new(args.opt("--out").ok_or(GRAFT_USAGE)?), false)?;
    let mut reports = out.as_os_str().to_os_string();
    reports.push(".graft");
    let reports = PathBuf::from(reports);
    output::check_new(&reports)?;
    project.ensure_not_game(&reports)?;
    if args.opt("--stock-locks").is_some() && args.opt("--stock").is_none() {
        return Err("--stock-locks requires --stock".into());
    }
    let steps = args.opt("--steps").unwrap_or("12");
    if !steps.parse::<usize>().is_ok_and(|v| (1..=200).contains(&v)) {
        return Err("--steps must be 1..200".into());
    }

    let base = Model::open(base_path)?;
    let donor = Glb::parse(&fs::read(source).map_err(|e| format!("{source}: {e}"))?)?;
    let bp = choose_base(
        &base,
        &part,
        args.opt("--base-mesh"),
        args.opt("--locks"),
        args,
    )?;
    let (dm, dp) = choose_donor(&donor, &part, args.opt("--from-mesh"))?;
    let stock = args
        .opt("--stock")
        .map(|p| Model::open(Path::new(p)))
        .transpose()?;
    let rp = stock
        .as_ref()
        .map(|r| choose_base(r, &part, None, args.opt("--stock-locks"), args).map(|p| (r, p)))
        .transpose()?;
    let (file, mut info) = graft::graft(&base, bp, &donor, dm, dp, rp)?;
    let rest = base.clips.is_empty();
    drop((base, donor, stock));

    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    let candidate = stage
        .path()
        .join(out.file_name().ok_or("missing output name")?);
    fs::write(&candidate, &file).map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let compared = Command::new(&exe)
        .arg("compare")
        .arg(base_path)
        .arg(&candidate)
        .args(["--json", "--fail-on", "joints,clips"])
        .output()
        .map_err(|e| e.to_string())?;
    if !compared.status.success() {
        return Err(format!(
            "graft compare failed to preserve the base joints or clips: {}",
            String::from_utf8_lossy(&compared.stderr)
        ));
    }
    let mut comparison: Value =
        serde_json::from_slice(&compared.stdout).map_err(|e| format!("compare report: {e}"))?;
    comparison["b"] = json!(out);
    let deformation = stage.path().join("deform");
    let mut cmd = Command::new(exe);
    cmd.arg("deform-check")
        .arg(&candidate)
        .arg("--ref")
        .arg(base_path)
        .arg("--out-dir")
        .arg(&deformation)
        .args(["--steps", steps, "--size", "196", "--top", "3"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if rest {
        cmd.arg("--rest");
    }
    let checked = cmd.output().map_err(|e| e.to_string())?;
    let deform_path = deformation.join("deform.json");
    if !deform_path.is_file() {
        return Err(format!(
            "graft deform-check did not finish: {}",
            String::from_utf8_lossy(&checked.stderr).trim()
        ));
    }
    let mut deform: Value =
        serde_json::from_slice(&fs::read(&deform_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let pass = deform["pass"]
        .as_bool()
        .ok_or("deform-check report has no verdict")?;
    deform["file"] = json!(out);
    info["output"] = json!(out);
    info["donor"] = json!(source);
    info["weight_reference"] = json!(args.opt("--stock").map(Path::new).unwrap_or(base_path));
    info["deform_check"] = json!(if pass { "PASS" } else { "FAIL" });
    info["rest_only"] = json!(rest);
    let write_report = |p: &Path, value: &Value| -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
        output::write_new(p, bytes.as_slice(), bytes.len() as u64)
    };
    fs::create_dir(&reports).map_err(|e| format!("{}: {e}", reports.display()))?;
    write_report(&reports.join("compare.json"), &comparison)?;
    fs::write(
        &deform_path,
        serde_json::to_vec_pretty(&deform).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    fs::rename(deformation, reports.join("deform")).map_err(|e| e.to_string())?;
    write_report(&reports.join("graft.json"), &info)?;
    output::write_new(&out, file.as_slice(), file.len() as u64)?;
    println!(
        "{}: replaced {} faces with {} donor faces, deform-check {}",
        out.display(),
        info["removed_triangles"],
        info["added_triangles"],
        if pass { "PASS" } else { "FAIL" }
    );
    println!("reports: {}", reports.display());
    Ok(if pass { 0 } else { 1 })
}
