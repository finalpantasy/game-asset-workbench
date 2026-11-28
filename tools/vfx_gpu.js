"use strict";

const VfxGpu = (() => {
    const PATH_KEYS = 13;
    // Two vec4 headers and 13 vec2 keys, padded to the storage struct's alignment.
    const STRIDE = 36;
    const shapes = {glow: 0, spark: 1, ribbon: 2, ring: 3};
    const vertices = [4, 4, PATH_KEYS * 2, 98];

    const particlesShader = `
struct Scene {
    viewport: vec4f,
    ground: vec4f,
}
struct Particle {
    color: vec4f,
    geometry: vec4f,
    keys: array<vec2f, 13>,
}
@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var<storage, read> particles: array<Particle>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
    @location(2) @interpolate(flat) shape: u32,
}

fn normal(delta: vec2f) -> vec2f {
    return vec2f(-delta.y, delta.x) / max(length(delta), 0.0001);
}

fn ringPoint(angle: f32, size: f32, progress: f32) -> vec2f {
    let wave = 1.0 + sin(angle * 8.0 + progress * 9.0) * (1.0 - progress) * 0.021;
    return (scene.ground.xy * cos(angle) + scene.ground.zw * sin(angle)) * size * wave;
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
    if shape == 0u {
        position = p.keys[0] + vec2f(u * 2.0 - 1.0, side) * size;
    } else if shape == 1u {
        let perpendicular = normal(p.keys[1] - p.keys[0]);
        position = p.keys[key] + perpendicular * size * side * 0.5;
    } else if shape == 2u {
        u /= 12.0;
        let perpendicular = normal(p.keys[min(key + 1u, 12u)] - p.keys[max(key, 1u) - 1u]);
        position = p.keys[key] + perpendicular * size * side * (0.05 + 0.95 * pow(u, 0.75)) * 2.2;
    } else {
        let angle = u * (6.28318530718 / 48.0);
        let perpendicular = normal(ringPoint(angle + 0.03, size, progress) -
                                   ringPoint(angle - 0.03, size, progress));
        let thickness = max(1.0, size * 0.047) * (1.0 - progress * 0.55) * 2.0;
        position = p.keys[0] + ringPoint(angle, size, progress) + perpendicular * side * thickness;
    }
    let ndc = position / scene.viewport.xy * vec2f(2.0, -2.0) - vec2f(1.0, -1.0);
    return Vertex(vec4f(ndc, 0.0, 1.0), vec2f(u, side), p.color, shape);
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
    let alpha = v.color.a * coverage;
    return vec4f(light * alpha, alpha);
}
`;

    const compositeShader = `
@group(0) @binding(0) var sceneImage: texture_2d<f32>;
@group(0) @binding(1) var<uniform> viewport: vec4f;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let points = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(points[i], 0.0, 1.0);
}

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

    function packFrame(data, effect, time, camera, visible) {
        const paint = effect.recipe.emitters.map(colors);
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
            const head = camera.project(VfxRender.point(p, age, layer));
            let span = 0;
            let previous = head;
            for (let i = trailKeys - 1; i >= 0; i--) {
                const point = i === trailKeys - 1 ? head : camera.project(VfxRender.point(p, start + i * step, layer));
                span += Math.abs(point[0] - previous[0]) + Math.abs(point[1] - previous[1]);
                data.set(point, offset + 8 + i * 2);
                previous = point;
            }
            if (trailKeys > 1 && span < .5) {
                shape = shapes.glow;
                width *= .5;
                data.set(head, offset + 8);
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
        const scene = new Float32Array(8);
        const sceneBuffer = device.createBuffer({size: scene.byteLength, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST});
        const storage = device.createBuffer({size: data.byteLength, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST});
        const target = device.createTexture({size: [width, height], format: hdr,
            usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING});
        const targetView = target.createView();
        const module = device.createShaderModule({code: particlesShader});
        const composite = device.createShaderModule({code: compositeShader});
        const layout = device.createBindGroupLayout({entries: [
            {binding: 0, visibility: GPUShaderStage.VERTEX, buffer: {type: "uniform"}},
            {binding: 1, visibility: GPUShaderStage.VERTEX, buffer: {type: "read-only-storage"}},
        ]});
        const pipelineLayout = device.createPipelineLayout({bindGroupLayouts: [layout]});
        const particleBindings = device.createBindGroup({layout, entries: [
            {binding: 0, resource: {buffer: sceneBuffer}}, {binding: 1, resource: {buffer: storage}},
        ]});
        const pipeline = (dstFactor) => {
            const blend = {srcFactor: "one", dstFactor, operation: "add"};
            return device.createRenderPipelineAsync({layout: pipelineLayout, vertex: {module},
                fragment: {module, targets: [{format: hdr, blend: {color: blend, alpha: blend}}]},
                primitive: {topology: "triangle-strip"}});
        };
        const [add, alpha, post] = await Promise.all([
            pipeline("one"), pipeline("one-minus-src-alpha"),
            device.createRenderPipelineAsync({layout: "auto", vertex: {module: composite},
                fragment: {module: composite, targets: [{format}]}}),
        ]);
        const pipelines = {add, alpha};
        const postBindings = device.createBindGroup({layout: post.getBindGroupLayout(0), entries: [
            {binding: 0, resource: targetView}, {binding: 1, resource: {buffer: sceneBuffer, size: 16}},
        ]});
        context.configure({device, format, alphaMode: "premultiplied"});
        const clearValue = {r: 0, g: 0, b: 0, a: 0};
        return {
            draw(effect, time, camera, visible, bloom) {
                const {runs, count, active} = packFrame(data, effect, time, camera, visible);
                const [ox, oy] = camera.project([0, 0, 0]);
                const [xx, xy] = camera.project([1, 0, 0]);
                const [zx, zy] = camera.project([0, 0, 1]);
                scene.set([width, height, bloom, 0, (xx - ox) / camera.scale, (xy - oy) / camera.scale,
                           (zx - ox) / camera.scale, (zy - oy) / camera.scale]);
                device.queue.writeBuffer(sceneBuffer, 0, scene);
                if (count) device.queue.writeBuffer(storage, 0, data, 0, count * STRIDE);
                const encoder = device.createCommandEncoder();
                const layers = encoder.beginRenderPass({colorAttachments: [
                    {view: targetView, clearValue, loadOp: "clear", storeOp: "store"},
                ]});
                layers.setBindGroup(0, particleBindings);
                for (const run of runs) {
                    layers.setPipeline(pipelines[run.blend]);
                    layers.draw(vertices[run.shape], run.count, 0, run.start);
                }
                layers.end();
                const present = encoder.beginRenderPass({colorAttachments: [
                    {view: context.getCurrentTexture().createView(), clearValue, loadOp: "clear", storeOp: "store"},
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
