"use strict";

const VfxGpu = (() => {
    const PATH_KEYS = 13;
    // Two vec4 headers followed by projected X, Y and depth for each key.
    const STRIDE = 8 + PATH_KEYS * 4;
    const shapes = {glow: 0, spark: 1, ribbon: 2, ring: 3};
    const vertices = [4, 4, PATH_KEYS * 2, 98];

    const sceneShader = `
struct Scene {
    viewport: vec4f,
    lens: vec4f,
    right: vec4f,
    up: vec4f,
    toward: vec4f,
    floor: vec4f,
    actor: vec4f,
}
@group(0) @binding(0) var<uniform> scene: Scene;

fn rayBase(pixel: vec2f) -> vec3f {
    let point = (pixel - scene.lens.xy) / scene.lens.z;
    return scene.right.xyz * point.x - scene.up.xyz * point.y;
}
`;
    const fullscreenShader = `
@vertex fn screenVertex(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let points = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(points[i], 0.0, 1.0);
}
`;
    const stageShader = sceneShader + fullscreenShader + `
struct StagePixel {
    @location(0) color: vec4f,
    @location(1) depth: f32,
}

const noHit = -1e9;

fn intersectPart(ray: vec3f, nearest: vec4f, center: vec3f, radii: vec3f) -> vec4f {
    let offset = (ray - center) / radii;
    let direction = scene.toward.xyz / radii;
    let a = dot(direction, direction);
    let h = dot(offset, direction);
    let discriminant = h * h - a * (dot(offset, offset) - 1.0);
    if discriminant < 0.0 { return nearest; }
    let depth = (-h + sqrt(discriminant)) / a;
    if depth <= nearest.w { return nearest; }
    return vec4f(normalize((offset + depth * direction) / radii), depth);
}

fn intersectActor(ray: vec3f) -> vec4f {
    let h = scene.actor.z;
    let r = scene.actor.w;
    let base = vec3f(scene.actor.x, scene.floor.x, scene.actor.y);
    var hit = vec4f(0.0, 0.0, 0.0, noHit);
    if h == 0.0 { return hit; }
    hit = intersectPart(ray, hit, base + vec3f(0.0, h * 0.88, 0.0), vec3f(r * 0.45, h * 0.12, r * 0.45));
    hit = intersectPart(ray, hit, base + vec3f(0.0, h * 0.63, 0.0), vec3f(r * 0.79, h * 0.22, r * 0.54));
    hit = intersectPart(ray, hit, base + vec3f(0.0, h * 0.45, 0.0), vec3f(r * 0.65, h * 0.12, r * 0.48));
    for (var side = -1.0; side <= 1.0; side += 2.0) {
        hit = intersectPart(ray, hit, base + vec3f(side * r * 0.82, h * 0.55, 0.0),
                            vec3f(r * 0.24, h * 0.19, r * 0.27));
        hit = intersectPart(ray, hit, base + vec3f(side * r * 0.33, h * 0.23, 0.0),
                            vec3f(r * 0.29, h * 0.23, r * 0.32));
    }
    return hit;
}

@fragment fn stageFragment(@builtin(position) position: vec4f) -> StagePixel {
    let ray = rayBase(position.xy);
    let actorHit = intersectActor(ray);
    if actorHit.w != noHit {
        let diffuse = max(0.0, dot(actorHit.xyz, normalize(vec3f(-0.48, 0.8, 0.66))));
        return StagePixel(vec4f(vec3f(0.048, 0.067, 0.083) * (0.55 + diffuse * 0.97), 1.0), actorHit.w);
    }
    if scene.toward.y > 0.001 {
        let depth = (scene.floor.x - ray.y) / scene.toward.y;
        let ground = ray.xz + scene.toward.xz * depth;
        let grid = abs(fract(ground + 0.5) - 0.5);
        let projectedX = scene.right.xz - scene.toward.xz * (scene.right.y / scene.toward.y);
        let projectedY = scene.up.xz - scene.toward.xz * (scene.up.y / scene.toward.y);
        let pixel = max((abs(projectedX) + abs(projectedY)) / scene.lens.z, vec2f(0.00001));
        let lines = 1.0 - smoothstep(0.0, 1.2, min(grid.x / pixel.x, grid.y / pixel.y));
        let color = vec3f(0.008, 0.012, 0.015) + vec3f(0.012, 0.017, 0.02) * lines;
        return StagePixel(vec4f(color, 1.0), noHit);
    }
    return StagePixel(vec4f(0.0), noHit);
}
`;
    const backgroundShader = fullscreenShader + `
@group(0) @binding(0) var stageImage: texture_2d<f32>;

@fragment fn backgroundFragment(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return textureLoad(stageImage, vec2i(position.xy), 0);
}
`;
    const particlesShader = sceneShader + `
struct Particle {
    color: vec4f,
    geometry: vec4f,
    keys: array<vec4f, 13>,
}
@group(0) @binding(1) var<storage, read> particles: array<Particle>;
@group(0) @binding(2) var actorDepth: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
    @location(2) @interpolate(flat) shape: u32,
    @location(3) depth: f32,
}

fn normal(delta: vec2f) -> vec2f {
    return vec2f(-delta.y, delta.x) / max(length(delta), 0.0001);
}

fn ringPoint(angle: f32, size: f32, progress: f32) -> vec3f {
    let wave = 1.0 + sin(angle * 8.0 + progress * 9.0) * (1.0 - progress) * 0.021;
    let offset = vec3f(cos(angle), 0.0, sin(angle)) * size * wave;
    return vec3f(dot(scene.right.xyz, offset), -dot(scene.up.xyz, offset),
                 dot(scene.toward.xyz, offset) / scene.lens.z);
}

@vertex fn vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Vertex {
    let p = particles[instance];
    let size = p.geometry.x;
    let progress = p.geometry.y;
    let shape = u32(p.geometry.z);
    let side = select(-1.0, 1.0, vertex % 2u == 0u);
    let key = vertex / 2u;
    var u = f32(key);
    var position: vec2f;
    var depth = p.keys[0].z;
    if shape == 0u {
        position = p.keys[0].xy + vec2f(u * 2.0 - 1.0, side) * size;
    } else if shape == 1u {
        let perpendicular = normal(p.keys[1].xy - p.keys[0].xy);
        position = p.keys[key].xy + perpendicular * size * side * 0.5;
        depth = p.keys[key].z;
    } else if shape == 2u {
        u /= 12.0;
        let perpendicular = normal(p.keys[min(key + 1u, 12u)].xy - p.keys[max(key, 1u) - 1u].xy);
        position = p.keys[key].xy + perpendicular * size * side * (0.05 + 0.95 * pow(u, 0.75)) * 2.2;
        depth = p.keys[key].z;
    } else {
        let angle = u * (6.28318530718 / 48.0);
        let radial = ringPoint(angle, size, progress);
        let perpendicular = normal(ringPoint(angle + 0.03, size, progress).xy -
                                   ringPoint(angle - 0.03, size, progress).xy);
        let thickness = max(1.0, size * 0.047) * (1.0 - progress * 0.55) * 2.0;
        position = p.keys[0].xy + radial.xy + perpendicular * side * thickness;
        depth += radial.z;
    }
    let ndc = position / scene.viewport.xy * vec2f(2.0, -2.0) - vec2f(1.0, -1.0);
    return Vertex(vec4f(ndc, 0.0, 1.0), vec2f(u, side), p.color, shape, depth);
}

@fragment fn fs(v: Vertex) -> @location(0) vec4f {
    let edge = abs(v.uv.y);
    var coverage: f32;
    var light = v.color.rgb;
    if v.shape == 0u {
        coverage = max(0.0, 1.0 - length(vec2f(v.uv.x * 2.0 - 1.0, v.uv.y)));
    } else if v.shape == 1u {
        coverage = 1.0 - smoothstep(0.6, 1.0, edge);
    } else {
        let core = exp(-edge * edge * 37.0);
        let aura = exp(-edge * edge * 5.0) * (1.0 - smoothstep(0.8, 1.0, edge));
        coverage = min(1.0, core * 0.7 + aura * 0.48);
        light = mix(light, vec3f(1.0), core * 0.26);
        if v.shape == 2u { coverage *= mix(0.12, 1.0, v.uv.x); }
    }
    if scene.viewport.w > 0.0 {
        let sceneDepth = textureLoad(actorDepth, vec2i(v.position.xy), 0).r;
        let height = rayBase(v.position.xy).y + scene.toward.y * v.depth;
        let clearance = min(v.depth - sceneDepth, height - scene.floor.x);
        coverage *= smoothstep(0.0, scene.floor.y, clearance);
    }
    let alpha = v.color.a * coverage;
    return vec4f(light * alpha, alpha);
}
`;

    const compositeShader = fullscreenShader + `
@group(0) @binding(0) var sceneImage: texture_2d<f32>;
@group(0) @binding(1) var<uniform> viewport: vec4f;

fn highlight(pixel: vec2i) -> vec3f {
    let edge = vec2i(textureDimensions(sceneImage)) - 1;
    return max(vec3f(0.0), textureLoad(sceneImage, clamp(pixel, vec2i(0), edge), 0).rgb - 0.12);
}

fn srgb(linear: vec3f) -> vec3f {
    return select(1.055 * pow(linear, vec3f(1.0 / 2.4)) - 0.055,
                  linear * 12.92, linear <= vec3f(0.0031308));
}

@fragment fn fs(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(position.xy);
    let base = textureLoad(sceneImage, pixel, 0);
    var halo = vec3f(0.0);
    if viewport.z > 0.0 {
        for (var y = -2; y <= 2; y++) {
            for (var x = -2; x <= 2; x++) {
                let distanceSquared = f32(x * x + y * y);
                halo += highlight(pixel + vec2i(x, y) * 3) * exp(-distanceSquared * 0.34);
            }
        }
        halo *= viewport.z * 0.085;
    }
    let light = base.rgb + halo;
    let peak = max(light.r, max(light.g, light.b));
    let alpha = clamp(max(base.a, peak), 0.0, 1.0);
    return vec4f(srgb(light / max(0.00001, max(alpha, peak))) * alpha, alpha);
}
`;

    function linear(value) {
        return value <= .04045 ? value / 12.92 : ((value + .055) / 1.055) ** 2.4;
    }

    function colors(layer) {
        return layer.color.map(hex => [1, 3, 5].map(i => Number.parseInt(hex.slice(i, i + 2), 16) / 255));
    }

    function packFrame(data, effect, time, camera, visible, stage) {
        const paint = effect.recipe.emitters.map(colors);
        const [tx, ty, tz] = camera.toward;
        const runs = [];
        let count = 0, active = 0;
        for (const p of effect.particles) {
            const age = time - p.birth;
            if (age < 0 || time >= p.birth + p.life || !visible[p.layer]) continue;
            active++;
            const layer = effect.recipe.emitters[p.layer];
            const progress = age / p.life;
            const {size, opacity} = VfxRender.appearance(layer, progress);
            if (!opacity || !size) continue;
            const offset = count * STRIDE;
            let shape = shapes[layer.style ?? "spark"];
            let width = Math.max(.5, size * camera.scale);
            const trailKeys = shape === shapes.ribbon ? PATH_KEYS : shape === shapes.spark ? 2 : 1;
            const start = Math.max(0, age - (layer.trail ?? .037));
            const step = trailKeys > 1 ? (age - start) / (trailKeys - 1) : 0;
            const head = VfxRender.point(p, age, layer);
            let span = 0;
            let previous;
            for (let i = trailKeys - 1; i >= 0; i--) {
                const world = i === trailKeys - 1 ? head : VfxRender.point(p, start + i * step, layer);
                const point = camera.project(world);
                if (previous) span += Math.abs(point[0] - previous[0]) + Math.abs(point[1] - previous[1]);
                const key = offset + 8 + i * 4;
                data.set(point, key);
                if (stage) data[key + 2] = world[0] * tx + world[1] * ty + world[2] * tz;
                previous = point;
            }
            if (trailKeys > 1 && span < .5) {
                shape = shapes.glow;
                width *= .5;
                const last = offset + 8 + (trailKeys - 1) * 4;
                data.copyWithin(offset + 8, last, last + 3);
            }
            const [birth, fade] = paint[p.layer];
            for (let c = 0; c < 3; c++) data[offset + c] = linear(birth[c] + (fade[c] - birth[c]) * progress);
            data[offset + 3] = opacity;
            data[offset + 4] = width;
            data[offset + 5] = progress;
            data[offset + 6] = shape;
            const blend = layer.blend ?? "add";
            const run = runs.at(-1);
            if (run?.shape === shape && run.blend === blend) run.count++;
            else runs.push({shape, blend, start: count, count: 1});
            count++;
        }
        return {runs, count, active};
    }

    async function start(canvas, capacity, fallback) {
        const adapter = await navigator.gpu?.requestAdapter();
        if (!adapter || adapter.info?.isFallbackAdapter) throw new Error("Hardware WebGPU is unavailable");
        const device = await adapter.requestDevice();
        try {
            const renderer = await createRenderer(canvas, device, capacity);
            device.lost.then(() => fallback(renderer, "WebGPU device lost. Using Canvas."));
            device.addEventListener("uncapturederror", (event) => {
                event.preventDefault();
                console.warn(event.error);
                fallback(renderer, "WebGPU could not draw this frame. Using Canvas.");
            });
            return renderer;
        } catch (error) {
            device.destroy();
            throw error;
        }
    }

    async function createRenderer(canvas, device, capacity) {
        const context = canvas.getContext("webgpu");
        if (!context) throw new Error("WebGPU canvas is unavailable");
        const format = navigator.gpu.getPreferredCanvasFormat();
        const hdr = "rgba16float";
        const {width, height} = canvas;
        const data = new Float32Array(capacity * STRIDE);
        const scene = new Float32Array(28);
        const sceneBuffer = device.createBuffer({size: scene.byteLength, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST});
        const storage = device.createBuffer({size: data.byteLength, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST});
        const surface = (format) => device.createTexture({size: [width, height], format,
            usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING}).createView();
        const targetView = surface(hdr), stageView = surface(hdr), depthView = surface("r32float");
        const module = device.createShaderModule({code: particlesShader});
        const composite = device.createShaderModule({code: compositeShader});
        const stageModule = device.createShaderModule({code: stageShader});
        const backgroundModule = device.createShaderModule({code: backgroundShader});
        const layout = device.createBindGroupLayout({entries: [
            {binding: 0, visibility: GPUShaderStage.VERTEX | GPUShaderStage.FRAGMENT, buffer: {type: "uniform"}},
            {binding: 1, visibility: GPUShaderStage.VERTEX, buffer: {type: "read-only-storage"}},
            {binding: 2, visibility: GPUShaderStage.FRAGMENT, texture: {sampleType: "unfilterable-float"}},
        ]});
        const pipelineLayout = device.createPipelineLayout({bindGroupLayouts: [layout]});
        const particleBindings = device.createBindGroup({layout, entries: [
            {binding: 0, resource: {buffer: sceneBuffer}}, {binding: 1, resource: {buffer: storage}},
            {binding: 2, resource: depthView},
        ]});
        const pipeline = (dstFactor) => {
            const blend = {srcFactor: "one", dstFactor, operation: "add"};
            return device.createRenderPipelineAsync({layout: pipelineLayout, vertex: {module},
                fragment: {module, targets: [{format: hdr, blend: {color: blend, alpha: blend}}]},
                primitive: {topology: "triangle-strip"}});
        };
        const [add, alpha, post, depthPass, background] = await Promise.all([
            pipeline("one"), pipeline("one-minus-src-alpha"),
            device.createRenderPipelineAsync({layout: "auto", vertex: {module: composite},
                fragment: {module: composite, targets: [{format}]}}),
            device.createRenderPipelineAsync({layout: "auto", vertex: {module: stageModule},
                fragment: {module: stageModule, targets: [{format: hdr}, {format: "r32float"}]}}),
            device.createRenderPipelineAsync({layout: "auto", vertex: {module: backgroundModule},
                fragment: {module: backgroundModule, targets: [{format: hdr}]}}),
        ]);
        const pipelines = {add, alpha};
        const postBindings = device.createBindGroup({layout: post.getBindGroupLayout(0), entries: [
            {binding: 0, resource: targetView}, {binding: 1, resource: {buffer: sceneBuffer, size: 16}},
        ]});
        const stageBindings = device.createBindGroup({layout: depthPass.getBindGroupLayout(0), entries: [
            {binding: 0, resource: {buffer: sceneBuffer}},
        ]});
        const backgroundBindings = device.createBindGroup({layout: background.getBindGroupLayout(0), entries: [
            {binding: 0, resource: stageView},
        ]});
        context.configure({device, format, alphaMode: "premultiplied"});
        const clearValue = {r: 0, g: 0, b: 0, a: 0};
        const attachment = (view) => ({view, clearValue, loadOp: "clear", storeOp: "store"});
        let stageKey;
        return {
            draw(effect, time, camera, visible, bloom, stage) {
                const {runs, count, active} = packFrame(data, effect, time, camera, visible, stage);
                const [ox, oy] = camera.project([0, 0, 0]);
                const actor = stage?.target;
                scene.set([
                    width, height, bloom, stage ? 1 : 0, ox, oy, camera.scale, 0,
                    ...camera.right, 0, ...camera.up, 0, ...camera.toward, 0,
                    stage?.floor ?? 0, stage?.softness ?? 1, 0, 0,
                    actor?.x ?? 0, actor?.z ?? 0, actor?.height ?? 0, actor?.radius ?? 0,
                ]);
                device.queue.writeBuffer(sceneBuffer, 0, scene);
                if (count) device.queue.writeBuffer(storage, 0, data, 0, count * STRIDE);
                const encoder = device.createCommandEncoder();
                if (stage) {
                    const key = scene.subarray(4).join(",");
                    if (key !== stageKey) {
                        const pass = encoder.beginRenderPass({colorAttachments: [attachment(stageView), attachment(depthView)]});
                        pass.setPipeline(depthPass);
                        pass.setBindGroup(0, stageBindings);
                        pass.draw(3);
                        pass.end();
                        stageKey = key;
                    }
                }
                const layers = encoder.beginRenderPass({colorAttachments: [
                    attachment(targetView),
                ]});
                if (stage) {
                    layers.setPipeline(background);
                    layers.setBindGroup(0, backgroundBindings);
                    layers.draw(3);
                }
                layers.setBindGroup(0, particleBindings);
                for (const run of runs) {
                    layers.setPipeline(pipelines[run.blend]);
                    layers.draw(vertices[run.shape], run.count, 0, run.start);
                }
                layers.end();
                const present = encoder.beginRenderPass({colorAttachments: [
                    attachment(context.getCurrentTexture().createView()),
                ]});
                present.setPipeline(post);
                present.setBindGroup(0, postBindings);
                present.draw(3);
                present.end();
                device.queue.submit([encoder.finish()]);
                return active;
            },
            dispose() {
                context.unconfigure();
                device.destroy();
            },
        };
    }

    return {start};
})();
