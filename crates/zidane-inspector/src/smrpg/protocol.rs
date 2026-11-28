use super::{decode_png, encode_png, short_id, snapshot, string, Catalog};
use image::imageops::FilterType;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

fn tool(name: &str, description: &str, input: Value) -> Value {
    json!({"name":name,"description":description,"inputSchema":input})
}

fn tools() -> Value {
    let id=json!({"type":"string","description":"Asset ID from smrpg_list_assets"});
    let variant=json!({"type":"string","default":"stock"});
    let output=json!({"type":"string","description":"New variant name using letters, digits, dashes or underscores"});
    let image=json!({"type":"integer","minimum":0,"default":0});
    json!({"tools":[
        tool("smrpg_list_assets","Search the local catalog by name, ID or category.",schema(json!({
            "query":{"type":"string"},"kind":{"enum":["Character","Item","Environment","Texture"]},
            "offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":100}
        }),&[])),
        tool("smrpg_inspect_asset","Get geometry, texture dimensions, image indices, and saved variants.",schema(json!({
            "asset":id,"variant":variant
        }),&["asset"])),
        tool("smrpg_select_asset","Show a stock asset or variant in the open GAW Super Mario RPG viewer.",schema(json!({
            "asset":id,"variant":variant
        }),&["asset"])),
        tool("smrpg_view_asset","Render a model at a chosen orbit angle or view a texture as an image.",schema(json!({
            "asset":id,"variant":variant,
            "yaw":{"type":"number","default":-20},"pitch":{"type":"number","default":10},
            "size":{"type":"integer","minimum":128,"maximum":1024,"default":768}
        }),&["asset"])),
        tool("smrpg_retexture","Replace one texture using a PNG from the catalog's inbox. Save a new variant.",schema(json!({
            "asset":id,"variant":variant,"image":image,"png":{"type":"string","description":"Relative PNG path inside inbox"},
            "output":output
        }),&["asset","png","output"])),
        tool("smrpg_prepare_paint","Export a registered reference PNG and material brief for painting or image-to-image. Optionally create a new UV layout for a color-only model.",schema(json!({
            "asset":id,"variant":variant,"image":image,"kit":output,"material":{"type":"string"},
            "longest":{"type":"integer","minimum":128,"maximum":4096,"default":4096},
            "fresh_uv":{"type":"boolean","default":false}
        }),&["asset","kit","material"])),
        tool("smrpg_apply_paint","Apply a full-canvas PNG from the catalog inbox to a prepared paint kit. Preserve the guide alpha and save a new variant.",schema(json!({
            "asset":id,"kit":{"type":"string"},"png":{"type":"string","description":"Relative PNG path inside inbox"},"output":output
        }),&["asset","kit","png","output"])),
        tool("smrpg_upscale","Upscale one model texture or standalone image into a new variant.",schema(json!({
            "asset":id,"variant":variant,"image":image,"longest":{"type":"integer","minimum":2,"maximum":4096},
            "model":{"enum":["lanczos","pbrify-v4"],"default":"lanczos"},"output":output
        }),&["asset","longest","output"]))
    ]})
}

fn number(args: &Value, key: &str, default: u64) -> Result<u64, String> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => value.as_u64().ok_or_else(|| format!("{key} must be a non-negative integer")),
    }
}

fn text_result(result: Value) -> Value {
    json!({"content":[{"type":"text","text":result.to_string()}],"structuredContent":result})
}

fn base64(bytes: &[u8]) -> String {
    const CODE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out=String::with_capacity(bytes.len().div_ceil(3)*4);
    for chunk in bytes.chunks(3) {
        let number=(u32::from(chunk[0])<<16) | (u32::from(*chunk.get(1).unwrap_or(&0))<<8) | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(CODE[(number>>18) as usize] as char);
        out.push(CODE[((number>>12)&63) as usize] as char);
        out.push(if chunk.len()>=2 { CODE[((number>>6)&63) as usize] as char } else { '=' });
        out.push(if chunk.len()==3 { CODE[(number&63) as usize] as char } else { '=' });
    }
    out
}

fn call(catalog: &Catalog, name: &str, args: &Value) -> Result<Value,String> {
    if name == "smrpg_list_assets" {
        let q=args["query"].as_str().unwrap_or("").to_lowercase();
        let kind=args["kind"].as_str();
        let offset=number(args,"offset",0)? as usize;
        let limit=number(args,"limit",40)?.clamp(1,100) as usize;
        let matches: Vec<_>=catalog.assets.iter().filter(|a| kind.is_none_or(|kind| a.kind==kind)
            && (a.name.to_lowercase().contains(&q) || a.id.contains(&q) || a.map.contains(&q))).collect();
        let items: Vec<_>=matches.iter().skip(offset).take(limit)
            .map(|a|json!({"id":a.id,"name":a.name,"kind":a.kind,"map":a.map})).collect();
        return Ok(text_result(json!({"total":matches.len(),"offset":offset,"assets":items,
            "pbrify_v4_available":catalog.pbrify.is_some()})));
    }
    let asset=catalog.get(string(args,"asset")?)?;
    let variant=args["variant"].as_str().unwrap_or("stock");
    let result=match name {
        "smrpg_select_asset" => catalog.select(asset,variant)?,
        "smrpg_inspect_asset" => {
            let (bytes,model)=catalog.paint_selection(asset,variant,0)?;
            let textures=if let Some(ref model)=model {
                model.images.iter().enumerate().map(|(i,im)|{
                    let size=decode_png(&im.bytes).map(|png|png.dimensions()).ok();
                    json!({"index":i,"name":im.name,"dimensions":size})
                }).collect::<Vec<_>>()
            } else {
                vec![json!({"index":0,"name":asset.name,"dimensions":decode_png(&bytes)?.dimensions()})]
            };
            let triangles=model.as_ref().map(|model|model.meshes.iter().map(|m|m.tris.len()).sum::<usize>());
            json!({"asset":asset.id,"name":asset.name,"kind":asset.kind,"map":asset.map,
                "variant":variant,"variants":catalog.variants(asset),"triangles":triangles,"textures":textures})
        }
        "smrpg_view_asset" => {
            let size=number(args,"size",768)?.clamp(128,1024) as u32;
            let path=catalog.variant_path(asset,variant)?;
            let yaw=args["yaw"].as_f64().unwrap_or(-20.).clamp(-360.,360.) as f32;
            let pitch=args["pitch"].as_f64().unwrap_or(10.).clamp(-85.,85.) as f32;
            let mut png=snapshot(&path,size,yaw,pitch)?;
            if asset.kind=="Texture" {
                let original=decode_png(&png)?;
                if original.width().max(original.height())>size {
                    png=encode_png(image::DynamicImage::ImageRgba8(original).resize(size,size,FilterType::Lanczos3).to_rgba8())?;
                }
            }
            return Ok(json!({"content":[{"type":"text","text":format!("{} · {}",asset.name,variant)},
                {"type":"image","data":base64(&png),"mimeType":"image/png"}]}));
        }
        "smrpg_retexture" => {
            let inbox=super::safe_path(&catalog.root,"inbox")?;
            let source=super::safe_path(&inbox,string(args,"png")?)?;
            let name=short_id(string(args,"output")?)?;
            catalog.retexture(asset,variant,number(args,"image",0)? as usize,&source,name)?
        }
        "smrpg_prepare_paint" => {
            let size = u32::try_from(number(args, "longest", 4096)?).map_err(|_| "Invalid resolution")?;
            catalog.prepare_paint(asset, variant, number(args,"image",0)? as usize, string(args,"kit")?,
                size, string(args,"material")?, args["fresh_uv"].as_bool().unwrap_or(false))?
        }
        "smrpg_apply_paint" => {
            let inbox = super::safe_path(&catalog.root, "inbox")?;
            let source = super::safe_path(&inbox, string(args, "png")?)?;
            catalog.apply_paint(asset, string(args,"kit")?, &source, string(args,"output")?)?
        }
        "smrpg_upscale" => {
            let name=short_id(string(args,"output")?)?;
            let longest=u32::try_from(number(args,"longest",4096)?).map_err(|_|"Invalid resolution")?;
            catalog.upscale(asset,variant,number(args,"image",0)? as usize,longest,
                args["model"].as_str().unwrap_or("lanczos"),name)?
        }
        _ => return Err(format!("Unknown tool {name}")),
    };
    Ok(text_result(result))
}

pub(super) fn serve(catalog: &Catalog) -> Result<(),String> {
    let stdin=io::stdin();
    let mut stdout=io::stdout().lock();
    for line in stdin.lock().lines() {
        let line=line.map_err(|e|e.to_string())?;
        if line.trim().is_empty() { continue; }
        let message: Value=match serde_json::from_str(&line) {
            Ok(msg)=>msg,
            Err(_) => {
                writeln!(stdout,"{}",json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}))
                    .map_err(|e|e.to_string())?;
                stdout.flush().map_err(|e|e.to_string())?;
                continue;
            }
        };
        let Some(id)=message.get("id") else { continue; };
        let params=&message["params"];
        let method=message["method"].as_str().unwrap_or("");
        let reply=match method {
            "initialize" => {
                let requested=params["protocolVersion"].as_str().unwrap_or("");
                let version=if matches!(requested,"2024-11-05"|"2025-03-26"|"2025-06-18"|"2025-11-25") {
                    requested
                } else { "2025-06-18" };
                Ok(json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"gaw-smrpg","version":"0.1.0"}}))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tools()),
            "tools/call" => Ok(string(params,"name").and_then(|name|call(catalog,name,&params["arguments"]))
                .unwrap_or_else(|e|json!({"isError":true,"content":[{"type":"text","text":e}]}))),
            _ => Err(json!({"code":-32601,"message":"Method not found"})),
        };
        let response=match reply {
            Ok(result)=>json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(error)=>json!({"jsonrpc":"2.0","id":id,"error":error}),
        };
        writeln!(stdout,"{response}").map_err(|e|e.to_string())?;
        stdout.flush().map_err(|e|e.to_string())?;
    }
    Ok(())
}
