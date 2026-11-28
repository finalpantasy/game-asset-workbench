//! Compare the authored animation keys independently of accessor and channel order.
use crate::glb::{Accessor, Glb};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

pub struct ClipDiff {
    pub name: String,
    pub a_index: Option<usize>,
    pub b_index: Option<usize>,
    pub status: &'static str,
    pub channels: Vec<ChannelDiff>,
    pub issues: Vec<String>,
}

pub struct ValueChange {
    pub key: usize,
    pub part: &'static str,
    pub component: usize,
    pub before: f64,
    pub after: f64,
}

pub struct ChannelDiff {
    pub first_value_change: Option<ValueChange>,
    pub a_index: Option<usize>,
    pub b_index: Option<usize>,
    pub target: String,
    pub changes: Vec<&'static str>,
    pub issues: Vec<String>,
}

impl ChannelDiff {
    pub fn description(&self) -> String {
        let details: Vec<_> = self
            .changes
            .iter()
            .copied()
            .chain(self.issues.iter().map(String::as_str))
            .collect();
        let mut description = format!("{}: {}", self.target, details.join(", "));
        if let Some(v) = &self.first_value_change {
            // Print FLOAT keys at their stored precision. Normalized integers may need f64.
            let display = |x: f64| {
                let single = x as f32;
                if f64::from(single) == x {
                    single.to_string()
                } else {
                    x.to_string()
                }
            };
            let part = match v.part {
                "in_tangent" => " incoming tangent,",
                "out_tangent" => " outgoing tangent,",
                _ => "",
            };
            description.push_str(&format!(
                " (key {},{} component {}: {} → {})",
                v.key,
                part,
                v.component,
                display(v.before),
                display(v.after)
            ));
        }
        description
    }
}

pub fn key_times(glb: &Glb, index: usize) -> Result<Vec<f64>, String> {
    let a = glb
        .list("accessors")
        .get(index)
        .ok_or_else(|| format!("missing time accessor {index}"))?;
    if a["componentType"] != 5126 || a["type"] != "SCALAR" {
        return Err(format!("time accessor {index} must be FLOAT SCALAR"));
    }
    let times = glb.accessor(index)?.data;
    if times.is_empty()
        || times[0] < 0.0
        || times.iter().any(|v| !v.is_finite())
        || times.windows(2).any(|w| w[1] <= w[0])
    {
        return Err(format!(
            "time accessor {index} needs finite, nonnegative, strictly increasing key times"
        ));
    }
    Ok(times)
}

pub fn key_values(
    glb: &Glb,
    sampler: &Value,
    path: &str,
    keys: usize,
) -> Result<(Accessor, usize), String> {
    let interpolation = interpolation(sampler)?;
    let blocks = match interpolation {
        "STEP" | "LINEAR" => 1,
        "CUBICSPLINE" => 3,
        other => return Err(format!("unsupported interpolation {other}")),
    };
    let output = index(&sampler["output"], "output accessor")?;
    let a = glb.accessor(output)?;
    let divisor = keys.checked_mul(blocks).ok_or("key count too large")?;
    if divisor == 0
        || a.count == 0
        || a.count % divisor != 0
        || a.data.iter().any(|v| !v.is_finite())
    {
        return Err(format!(
            "invalid output accessor {output} for {keys} keys ({interpolation})"
        ));
    }
    let elements = a.count / divisor;
    let valid = match path {
        "rotation" => elements == 1 && a.ncomp == 4,
        "translation" | "scale" => elements == 1 && a.ncomp == 3,
        "weights" => a.ncomp == 1,
        _ => true,
    };
    if !valid {
        return Err(format!(
            "output accessor {output} has the wrong shape for {path}"
        ));
    }
    Ok((a, blocks))
}

pub fn interpolation(sampler: &Value) -> Result<&str, String> {
    sampler.get("interpolation").map_or(Ok("LINEAR"), |v| {
        v.as_str()
            .ok_or_else(|| "invalid interpolation".to_string())
    })
}

fn index(v: &Value, what: &str) -> Result<usize, String> {
    v.as_u64()
        .and_then(|i| usize::try_from(i).ok())
        .ok_or_else(|| format!("invalid {what} index"))
}

#[derive(Clone, Copy, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Identity<'a> {
    Named(&'a str, usize),
    Unnamed(usize),
}

pub(crate) fn identities(records: &[Value]) -> Vec<Identity<'_>> {
    let mut seen = HashMap::new();
    records
        .iter()
        .enumerate()
        .map(|(i, r)| match r["name"].as_str() {
            None => Identity::Unnamed(i),
            Some(name) => {
                let n = seen.entry(name).or_insert(0);
                let id = Identity::Named(name, *n);
                *n += 1;
                id
            }
        })
        .collect()
}

// Preserve source order and consume each occurrence once.
fn pairs<K: Eq + Hash>(a: &[K], b: &[K]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut available: HashMap<&K, VecDeque<usize>> = HashMap::new();
    for (j, k) in b.iter().enumerate() {
        available.entry(k).or_default().push_back(j);
    }
    let mut used = vec![false; b.len()];
    let mut rows = Vec::new();
    for (i, k) in a.iter().enumerate() {
        let j = available.get_mut(k).and_then(VecDeque::pop_front);
        if let Some(j) = j {
            used[j] = true;
        }
        rows.push((Some(i), j));
    }
    rows.extend((0..b.len()).filter(|&j| !used[j]).map(|j| (None, Some(j))));
    rows
}

#[derive(PartialEq, Eq, Hash)]
enum Target<'a> {
    Node(Identity<'a>, &'a str),
    Pointer(&'a str),
    Invalid(usize),
}

fn target<'a>(nodes: &[Identity<'a>], ch: &'a Value, channel: usize) -> (Target<'a>, String) {
    let t = &ch["target"];
    let path = t["path"].as_str().unwrap_or("");
    if path == "pointer" {
        if let Some(p) = t["extensions"]["KHR_animation_pointer"]["pointer"].as_str() {
            return (Target::Pointer(p), p.into());
        }
    } else if matches!(path, "rotation" | "translation" | "scale" | "weights") {
        if let Ok(i) = index(&t["node"], "node") {
            if let Some(id) = nodes.get(i) {
                let name = match id {
                    Identity::Named(n, _) => format!(" ({n})"),
                    _ => String::new(),
                };
                return (
                    Target::Node(*id, path),
                    format!("node {i}{name} {path}"),
                );
            }
        }
    }
    (
        Target::Invalid(channel),
        format!("channel {channel} ({path})"),
    )
}

struct Samples<'a> {
    mode: &'a str,
    times: Vec<f64>,
    values: Accessor,
}

fn samples<'a>(glb: &Glb, clip: &'a Value, ch: &Value) -> Result<Samples<'a>, String> {
    let i = index(&ch["sampler"], "sampler")?;
    let sampler = clip["samplers"]
        .get(i)
        .ok_or_else(|| format!("missing sampler {i}"))?;
    let times = key_times(glb, index(&sampler["input"], "input accessor")?)?;
    let mode = interpolation(sampler)?;
    let (values, _) = key_values(
        glb,
        sampler,
        ch["target"]["path"].as_str().unwrap_or(""),
        times.len(),
    )?;
    Ok(Samples {
        mode,
        times,
        values,
    })
}

fn first_value_change(a: &Samples, b: &Samples) -> Option<ValueChange> {
    let cubic = a.mode == "CUBICSPLINE";
    if cubic != (b.mode == "CUBICSPLINE") || a.values.ncomp != b.values.ncomp {
        return None;
    }
    let stride = a.values.data.len() / a.times.len();
    if stride != b.values.data.len() / b.times.len() {
        return None;
    }
    let width = if cubic { stride / 3 } else { stride };
    let (i, (&before, &after)) = a
        .values
        .data
        .iter()
        .zip(&b.values.data)
        .enumerate()
        .find(|(_, (x, y))| x != y)?;
    let part = if cubic {
        ["in_tangent", "value", "out_tangent"][i % stride / width]
    } else {
        "value"
    };
    Some(ValueChange {
        key: i / stride,
        part,
        component: i % width,
        before,
        after,
    })
}

fn compare_channels(
    row: &mut ClipDiff,
    glbs: [&Glb; 2],
    clips: [&Value; 2],
    nodes: [&[Identity]; 2],
) {
    let mut channels = [&[][..]; 2];
    for side in 0..2 {
        match clips[side]["channels"]
            .as_array()
            .filter(|list| !list.is_empty())
        {
            Some(entries) => channels[side] = entries,
            None => row
                .issues
                .push(format!("{}: missing or empty channels", ["A", "B"][side])),
        }
    }
    if !row.issues.is_empty() {
        row.status = "unverified";
        return;
    }
    let targets = |s: usize| {
        channels[s]
            .iter()
            .enumerate()
            .map(|(i, ch)| target(nodes[s], ch, i))
            .unzip::<_, _, Vec<_>, Vec<_>>()
    };
    let (ak, al) = targets(0);
    let (bk, bl) = targets(1);
    for (ai, bi) in pairs(&ak, &bk) {
        let label = ai.map(|i| &al[i]).or_else(|| bi.map(|i| &bl[i])).unwrap();
        let mut channel = ChannelDiff {
            a_index: ai,
            b_index: bi,
            target: label.clone(),
            first_value_change: None,
            changes: vec![],
            issues: vec![],
        };
        if ai.is_some_and(|i| matches!(ak[i], Target::Invalid(_)))
            || bi.is_some_and(|i| matches!(bk[i], Target::Invalid(_)))
        {
            channel
                .issues
                .push("unsupported or incomplete target".into());
        } else {
            match (ai, bi) {
                (Some(i), Some(j)) => {
                    let a = samples(glbs[0], clips[0], &channels[0][i]);
                    let b = samples(glbs[1], clips[1], &channels[1][j]);
                    match (a, b) {
                        (Ok(a), Ok(b)) => {
                            if a.mode != b.mode {
                                channel.changes.push("interpolation");
                            }
                            if a.times != b.times {
                                channel.changes.push("times");
                            }
                            if a.values.ncomp != b.values.ncomp || a.values.data != b.values.data {
                                channel.changes.push("values");
                                channel.first_value_change = first_value_change(&a, &b);
                            }
                        }
                        (a, b) => {
                            for (side, err) in [("A", a.err()), ("B", b.err())] {
                                if let Some(e) = err {
                                    channel.issues.push(format!("{side}: {e}"));
                                }
                            }
                        }
                    }
                }
                (None, Some(_)) => channel.changes.push("added"),
                (Some(_), None) => channel.changes.push("removed"),
                _ => unreachable!(),
            }
        }
        if !channel.changes.is_empty() || !channel.issues.is_empty() {
            row.channels.push(channel);
        }
    }
    row.status = if row.channels.iter().any(|ch| !ch.changes.is_empty()) {
        "changed"
    } else if row.channels.is_empty() {
        "same"
    } else {
        "unverified"
    };
}

pub fn compare(a: &Glb, b: &Glb) -> Vec<ClipDiff> {
    let clips = [a.list("animations"), b.list("animations")];
    let nodes = [identities(a.list("nodes")), identities(b.list("nodes"))];
    pairs(&identities(clips[0]), &identities(clips[1]))
        .into_iter()
        .map(|(ai, bi)| {
            let (clip, i) = ai.map(|i| (&clips[0][i], i)).unwrap_or_else(|| {
                let j = bi.unwrap();
                (&clips[1][j], j)
            });
            let name = clip["name"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("clip{i}"));
            let mut row = ClipDiff {
                name,
                a_index: ai,
                b_index: bi,
                status: "same",
                channels: vec![],
                issues: vec![],
            };
            match (ai, bi) {
                (Some(i), Some(j)) => compare_channels(
                    &mut row,
                    [a, b],
                    [&clips[0][i], &clips[1][j]],
                    [&nodes[0], &nodes[1]],
                ),
                (Some(_), None) => row.status = "removed",
                (None, Some(_)) => row.status = "added",
                _ => unreachable!(),
            }
            row
        })
        .collect()
}
