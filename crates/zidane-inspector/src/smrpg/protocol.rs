use super::{decode_png, encode_png, short_id, snapshot, string, Catalog, Model};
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

fn validate_arguments(schema: &Value, args: &Value) -> Result<(), String> {
    let args = args.as_object().ok_or("arguments must be an object")?;
    let properties = &schema["properties"];
    for (name, value) in args {
        let field = properties.get(name).ok_or_else(|| format!("Unknown argument: {name}"))?;
        let valid_type = match field["type"].as_str() {
            Some("string") => value.is_string(),
            Some("integer") => value.as_u64().is_some(),
            Some("number") => value.is_number(),
            Some("boolean") => value.is_boolean(),
            _ => true,
        };
        if !valid_type {
            return Err(format!("{name} must be of type {}", field["type"]));
        }
        if field["enum"].as_array().is_some_and(|choices| !choices.contains(value)) {
            return Err(format!("{name} must be one of {}", field["enum"]));
        }
        if let Some(number) = value.as_u64() {
            if field["minimum"].as_u64().is_some_and(|minimum| number < minimum)
                || field["maximum"].as_u64().is_some_and(|maximum| number > maximum)
            {
                return Err(format!("{name} is out of range"));
            }
        }
    }
    for name in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !args.contains_key(name) {
            return Err(format!("Missing required argument: {name}"));
        }
    }
    Ok(())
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
        let limit=number(args,"limit",40)? as usize;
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
            let path = catalog.variant_path(asset, variant)?;
            let (textures, triangles) = if asset.kind == "Texture" {
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let size = decode_png(&bytes)?.dimensions();
                (vec![json!({"index":0,"name":asset.name,"dimensions":size})], None)
            } else {
                let model = Model::open(&path)?;
                let textures = model.images.iter().enumerate().map(|(i,im)|{
                    let size=decode_png(&im.bytes).map(|png|png.dimensions()).ok();
                    json!({"index":i,"name":im.name,"dimensions":size})
                }).collect::<Vec<_>>();
                let triangles = model.meshes.iter().map(|m| m.tris.len()).sum::<usize>();
                (textures, Some(triangles))
            };
            json!({"asset":asset.id,"name":asset.name,"kind":asset.kind,"map":asset.map,
                "variant":variant,"variants":catalog.variants(asset),"triangles":triangles,"textures":textures})
        }
        "smrpg_view_asset" => {
            let size=number(args,"size",768)? as u32;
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

fn call_request(catalog: &Catalog, definitions: &[Value], params: &Value) -> Result<Value, String> {
    let name = string(params, "name")?;
    let definition = definitions.iter().find(|tool| tool["name"] == name)
        .ok_or_else(|| format!("Unknown tool: {name}"))?;
    let empty = json!({});
    let args = params.get("arguments").unwrap_or(&empty);
    validate_arguments(&definition["inputSchema"], args)?;
    call(catalog, name, args)
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn handle_line(line: &[u8], catalog: &Catalog, definitions: &Value) -> Option<Value> {
    let Ok(message) = serde_json::from_slice::<Value>(line) else {
        return Some(rpc_error(&Value::Null, -32700, "Parse error"));
    };
    let method = message["method"].as_str().filter(|_| message["jsonrpc"] == "2.0");
    let Some(method) = method else {
        return Some(rpc_error(&Value::Null, -32600, "Invalid request"));
    };
    let id = message.get("id")?;
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return Some(rpc_error(&Value::Null, -32600, "Invalid request"));
    }
    if message.get("params").is_some_and(|params| !params.is_object()) {
        return Some(rpc_error(id, -32602, "Params must be an object"));
    }
    let params = &message["params"];
    let result = match method {
        "initialize" => {
            if params.get("protocolVersion").is_some_and(|version| !version.is_string()) {
                return Some(rpc_error(id, -32602, "protocolVersion must be a string"));
            }
            let requested = params["protocolVersion"].as_str().unwrap_or("");
            let version = match requested {
                "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25" => requested,
                _ => "2025-06-18",
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"gaw-smrpg","version":"0.1.0"}})
        }
        "ping" => json!({}),
        "tools/list" => definitions.clone(),
        "tools/call" => {
            let tools = definitions["tools"].as_array().expect("tool definitions have a tools array");
            call_request(catalog, tools, params)
                .unwrap_or_else(|error| json!({"isError":true,"content":[{"type":"text","text":error}]}))
        }
        _ => return Some(rpc_error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub(super) fn serve(catalog: &Catalog) -> Result<(), String> {
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let definitions = tools();
    let mut line = Vec::new();
    while stdin.read_until(b'\n', &mut line).map_err(|e| e.to_string())? != 0 {
        if !line.iter().all(u8::is_ascii_whitespace) {
            if let Some(response) = handle_line(&line, catalog, &definitions) {
                writeln!(stdout, "{response}").map_err(|e| e.to_string())?;
                stdout.flush().map_err(|e| e.to_string())?;
            }
        }
        line.clear();
    }
    Ok(())
}
