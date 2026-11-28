"use strict";

const VfxRender = (() => {
    const views = {xy: [0, 1], zy: [2, 1], xz: [0, 2], "3q": null};

    function coefficients(drag, age) {
        const power = drag * age;
        if (power < .001) {
            return [age * (1 - power / 2 + power * power / 6),
                    age * age * (.5 - power / 6 + power * power / 24)];
        }
        const travel = (1 - Math.exp(-power)) / drag;
        return [travel, (age - travel) / drag];
    }

    function turnTime(speed, gravity, drag) {
        return drag ? Math.log1p(-speed * drag / gravity) / drag : -speed / gravity;
    }

    function position(origin, velocity, gravity, drag, age) {
        const [travel, fall] = coefficients(drag, age);
        return origin.map((v, i) => v + velocity[i] * travel + gravity[i] * fall);
    }

    function contactTime(height, speed, gravity, drag, remaining, floor) {
        let low = 0;
        if (speed > 0) {
            if (gravity >= 0) return null;
            low = turnTime(speed, gravity, drag);
        } else if (speed === 0 && gravity >= 0) {
            return null;
        }
        let high = speed < 0 && gravity > 0 ? Math.min(remaining, turnTime(speed, gravity, drag)) : remaining;
        if (high <= low) return null;
        const y = (age) => {
            const [travel, fall] = coefficients(drag, age);
            return height + speed * travel + gravity * fall;
        };
        if (height <= floor && low === 0) return 0;
        if (y(high) > floor) return null;
        for (let i = 0; i < 44; i++) {
            const center = (low + high) * .5;
            if (y(center) > floor) low = center;
            else high = center;
        }
        return high;
    }

    // Match vfx_physics.py when browser edits invalidate the baked flight.
    function floorSegments(particle, layer) {
        const floor = layer.floor, drag = layer.drag ?? 0;
        let origin = [...particle.origin], velocity = [...particle.velocity];
        const gravity = [...(layer.gravity ?? [0, 0, 0])];
        origin[1] = Math.max(origin[1], floor.height);
        let age = 0, contacts = 0;
        const flight = [];
        while (age < particle.life) {
            if (origin[1] === floor.height && velocity[1] === 0 && gravity[1] <= 0) gravity[1] = 0;
            const segment = {age, origin, velocity, gravity_y: gravity[1]};
            if (flight.at(-1)?.age === age) flight[flight.length - 1] = segment;
            else flight.push(segment);
            const hit = contactTime(origin[1], velocity[1], gravity[1], drag, particle.life - age, floor.height);
            if (hit === null || age + hit >= particle.life) break;
            const [travel] = coefficients(drag, hit);
            const damping = Math.exp(-drag * hit);
            origin = position(origin, velocity, gravity, drag, hit);
            origin[1] = floor.height;
            const incoming = velocity.map((v, i) => v * damping + gravity[i] * travel);
            contacts++;
            let rebound = Math.max(0, -incoming[1] * floor.restitution);
            if (rebound <= .05 || contacts >= 8) {
                rebound = 0;
                gravity[1] = Math.max(0, gravity[1]);
            }
            const tangent = 1 - floor.friction;
            velocity = [incoming[0] * tangent, rebound, incoming[2] * tangent];
            age += hit;
        }
        return {flight, contacts};
    }

    function updateFlight(effect, index) {
        const layer = effect.recipe.emitters[index];
        for (const particle of effect.particles) {
            if (particle.layer !== index) continue;
            if (layer.floor) {
                const result = floorSegments(particle, layer);
                particle.flight = result.flight;
                particle.floor_contacts = result.contacts;
            } else {
                delete particle.flight;
                delete particle.floor_contacts;
            }
        }
    }

    function point(particle, age, layer) {
        const gravity = layer.gravity ?? [0, 0, 0], drag = layer.drag ?? 0;
        const segment = particle.flight?.findLast(segment => segment.age <= age);
        const p = segment
            ? position(segment.origin, segment.velocity, [gravity[0], segment.gravity_y, gravity[2]], drag, age - segment.age)
            : position(particle.origin, particle.velocity, gravity, drag, age);
        const vortex = layer.vortex;
        if (!vortex?.turns) return p;
        const travel = vortex.decay ? -Math.expm1(-vortex.decay * age) / vortex.decay : age;
        const angle = Math.PI * 2 * vortex.turns * travel;
        const [cx, cz] = vortex.center, dx = p[0] - cx, dz = p[2] - cz;
        const cosine = Math.cos(angle), sine = Math.sin(angle);
        return [cx + dx * cosine - dz * sine, p[1], cz + dx * sine + dz * cosine];
    }

    function curve(keys, age, fallback) {
        if (!keys) return fallback;
        for (let i = 1; i < keys.length; i++) {
            const [left, a] = keys[i - 1], [right, b] = keys[i];
            if (age <= right) return a + (b - a) * (age - left) / (right - left);
        }
        return keys.at(-1)[1];
    }

    function appearance(layer, progress) {
        progress = Math.min(1, Math.max(0, progress));
        return {size: layer.size * curve(layer.envelope?.size, progress, 1),
                opacity: curve(layer.envelope?.opacity, progress, (1 - progress) ** 2)};
    }

    function bounds(effect) {
        const low = [Infinity, Infinity, Infinity], high = [-Infinity, -Infinity, -Infinity];
        for (const particle of effect.particles) {
            const layer = effect.recipe.emitters[particle.layer];
            const drag = layer.drag ?? 0, gravity = layer.gravity ?? [0, 0, 0];
            const flight = particle.flight ?? [{age: 0, origin: particle.origin,
                velocity: particle.velocity, gravity_y: gravity[1]}];
            const localLow = [Infinity, Infinity, Infinity], localHigh = [-Infinity, -Infinity, -Infinity];
            for (const [i, segment] of flight.entries()) {
                const length = (flight[i + 1]?.age ?? particle.life) - segment.age;
                const force = [gravity[0], segment.gravity_y, gravity[2]];
                const ages = [0, length];
                segment.velocity.forEach((speed, axis) => {
                    if (speed * force[axis] >= 0) return;
                    const turn = turnTime(speed, force[axis], drag);
                    if (turn < length) ages.push(turn);
                });
                for (const age of ages) {
                    position(segment.origin, segment.velocity, force, drag, age).forEach((v, axis) => {
                        localLow[axis] = Math.min(localLow[axis], v);
                        localHigh[axis] = Math.max(localHigh[axis], v);
                    });
                }
            }
            if (layer.vortex?.turns) {
                // Every rotated point lies in the disk enclosing its unrotated XZ bounds.
                const [x, z] = layer.vortex.center;
                const radius = Math.hypot(Math.max(Math.abs(localLow[0] - x), Math.abs(localHigh[0] - x)),
                                          Math.max(Math.abs(localLow[2] - z), Math.abs(localHigh[2] - z)));
                localLow[0] = x - radius;
                localHigh[0] = x + radius;
                localLow[2] = z - radius;
                localHigh[2] = z + radius;
            }
            const maxSize = layer.envelope?.size ? Math.max(...layer.envelope.size.map(key => key[1])) : 1;
            const radius = layer.size * maxSize * (layer.style === "ribbon" ? 2.4 : 1);
            for (let axis = 0; axis < 3; axis++) {
                low[axis] = Math.min(low[axis], localLow[axis] - radius);
                high[axis] = Math.max(high[axis], localHigh[axis] + radius);
            }
        }
        return [low, high];
    }

    function camera(canvas, view, limits, zoom = 1) {
        if (view === "3q") return angledCamera(canvas, limits, zoom);
        const [a, b] = views[view];
        const [low, high] = limits;
        const scale = Math.min(canvas.width * .77 / Math.max(high[a] - low[a], .25),
                               canvas.height * .77 / Math.max(high[b] - low[b], .25)) * zoom;
        const mid = low.map((value, i) => (value + high[i]) / 2);
        const right = [0, 0, 0], up = [0, 0, 0];
        right[a] = up[b] = 1;
        const toward = {xy: [0, 0, 1], zy: [-1, 0, 0], xz: [0, 1, 0]}[view];
        return {scale, right, up, toward, project: (p) => [canvas.width / 2 + (p[a] - mid[a]) * scale,
                                        canvas.height / 2 - (p[b] - mid[b]) * scale]};
    }

    function angledCamera(canvas, [low, high], zoom) {
        // Fixed orthonormal basis, looking down so the wrap around Y remains visible.
        const right = [Math.cos(Math.PI / 6), 0, -Math.sin(Math.PI / 6)];
        const tilt = Math.PI / 5;
        const up = [-Math.sin(Math.PI / 6) * Math.sin(tilt), Math.cos(tilt),
                    -Math.cos(Math.PI / 6) * Math.sin(tilt)];
        const toward = [Math.sin(Math.PI / 6) * Math.cos(tilt), Math.sin(tilt),
                        Math.cos(Math.PI / 6) * Math.cos(tilt)];
        const mid = low.map((value, i) => (value + high[i]) / 2);
        const dimensions = high.map((value, i) => value - low[i]);
        const span = (axis) => axis.reduce((sum, v, i) => sum + Math.abs(v) * dimensions[i], 0);
        const scale = .77 * zoom * Math.min(canvas.width / Math.max(span(right), .25),
                                            canvas.height / Math.max(span(up), .25));
        const projection = (point, axis) => axis.reduce((sum, value, i) => sum + (point[i] - mid[i]) * value, 0);
        return {scale, right, up, toward, project: (point) => [canvas.width / 2 + projection(point, right) * scale,
                                            canvas.height / 2 - projection(point, up) * scale]};
    }

    function colorOf(colors, fraction, alpha, white = 0) {
        const c = colors.map((color) => [1, 3, 5].map((i) => Number.parseInt(color.slice(i, i + 2), 16)));
        const rgb = c[0].map((value, i) => Math.round((value + (c[1][i] - value) * fraction) * (1 - white) + 255 * white));
        return "rgba(" + rgb.join(",") + "," + alpha + ")";
    }

    function ribbonStrip(ctx, points, width, pigment) {
        const n = points.length - 1;
        const edges = [[], []];
        for (let i = 0; i <= n; i++) {
            const [x, y] = points[i], a = points[Math.max(0, i - 1)], b = points[Math.min(n, i + 1)];
            const dx = b[0] - a[0], dy = b[1] - a[1];
            const h = Math.hypot(dx, dy);
            const radius = width * (.05 + .95 * (i / n) ** .75);
            const u = h > 1e-5 ? -dy * radius / h : 0;
            const v = h > 1e-5 ? dx * radius / h : radius;
            edges[0].push([x + u, y + v]);
            edges[1].push([x - u, y - v]);
        }
        ctx.beginPath();
        ctx.moveTo(...edges[0][0]);
        for (const [x, y] of edges[0].slice(1)) ctx.lineTo(x, y);
        for (const [x, y] of edges[1].reverse()) ctx.lineTo(x, y);
        ctx.closePath();
        ctx.fillStyle = pigment;
        ctx.fill();
    }

    function drawRibbon(ctx, particle, age, layer, camera, progress, width, opacity) {
        const start = Math.max(0, age - (layer.trail ?? .037));
        const segments = 12;
        const points = Array.from({length: segments + 1}, (_, i) =>
            camera.project(point(particle, start + (age - start) * i / segments, layer)));
        const tail = points[0], head = points.at(-1);
        const length = points.slice(1).reduce((sum, [x, y], i) => sum + Math.hypot(x - points[i][0], y - points[i][1]), 0);
        if (length < .5) {
            ctx.fillStyle = colorOf(layer.color, progress, opacity, .35);
            ctx.beginPath();
            ctx.arc(...head, width * .5, 0, Math.PI * 2);
            ctx.fill();
            return;
        }
        const shade = (intensity, white = 0) => {
            if (Math.hypot(head[0] - tail[0], head[1] - tail[1]) < .5) {
                return colorOf(layer.color, progress, opacity * intensity * .65, white);
            }
            const paint = ctx.createLinearGradient(...tail, ...head);
            paint.addColorStop(0, colorOf(layer.color, progress, 0, white));
            paint.addColorStop(.45, colorOf(layer.color, progress, opacity * intensity * .46, white));
            paint.addColorStop(1, colorOf(layer.color, progress, opacity * intensity, white));
            return paint;
        };
        ribbonStrip(ctx, points, width * 2.2, shade(.075));
        ribbonStrip(ctx, points, width * 1.24, shade(.21));
        ribbonStrip(ctx, points, width * .56, shade(.86, .12));
        ribbonStrip(ctx, points, width * .21, shade(.72, .67));
    }

    function drawRing(ctx, center, size, camera, color, progress, opacity) {
        const vertices = 48;
        ctx.beginPath();
        for (let i = 0; i < vertices; i++) {
            const angle = Math.PI * 2 * i / vertices;
            const profile = 1 + Math.sin(angle * 8 + progress * 9) * (1 - progress) * .021;
            const [x, y] = camera.project([center[0] + Math.cos(angle) * size * profile, center[1],
                                            center[2] + Math.sin(angle) * size * profile]);
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
        }
        ctx.closePath();
        ctx.lineCap = "round";
        const thickness = Math.max(1, size * camera.scale * .047) * (1 - progress * .55);
        for (const [width, intensity, white] of [[4, .13, 0], [1.7, .36, .08], [.7, .84, .47]]) {
            ctx.lineWidth = width * thickness;
            ctx.strokeStyle = colorOf(color, progress, opacity * intensity, white);
            ctx.stroke();
        }
    }

    function draw(ctx, effect, time, camera, visible) {
        let active = 0;
        for (const p of effect.particles) {
            const age = time - p.birth;
            if (age < 0 || time >= p.birth + p.life || !visible[p.layer]) continue;
            active++;
            const layer = effect.recipe.emitters[p.layer];
            const progress = age / p.life;
            const {size, opacity} = appearance(layer, progress);
            if (!size || !opacity) continue;
            const width = Math.max(.5, size * camera.scale);
            const center = point(p, age, layer);
            const [x, y] = camera.project(center);
            ctx.globalCompositeOperation = (layer.blend ?? "add") === "add" ? "lighter" : "source-over";
            if (layer.style === "ring") {
                drawRing(ctx, center, size, camera, layer.color, progress, opacity);
            } else if (layer.style === "ribbon") {
                drawRibbon(ctx, p, age, layer, camera, progress, width, opacity);
            } else if ((layer.style ?? "spark") === "spark") {
                const [tx, ty] = camera.project(point(p, Math.max(0, age - (layer.trail ?? .037)), layer));
                ctx.strokeStyle = colorOf(layer.color, progress, opacity);
                ctx.fillStyle = ctx.strokeStyle;
                ctx.lineWidth = width;
                ctx.lineCap = "round";
                if (Math.hypot(x - tx, y - ty) < .5) {
                    ctx.fillRect(x - width / 2, y - width / 2, width, width);
                } else {
                    ctx.beginPath(); ctx.moveTo(tx, ty); ctx.lineTo(x, y); ctx.stroke();
                }
            } else {
                const gradient = ctx.createRadialGradient(x, y, 0, x, y, width);
                gradient.addColorStop(0, colorOf(layer.color, progress, opacity));
                gradient.addColorStop(1, colorOf(layer.color, progress, 0));
                ctx.fillStyle = gradient;
                ctx.fillRect(x - width, y - width, width * 2, width * 2);
            }
        }
        return active;
    }

    function bake(effect, {fps, size, columns, view}) {
        const integer = (value, min, max) => Number.isInteger(value) && value >= min && value <= max;
        if (!integer(fps, 1, 60) || !integer(size, 16, 512) || !integer(columns, 1, 32) ||
            !Object.hasOwn(views, view)) throw new Error("Choose 1–60 fps, a 16–512 px tile, 1–32 columns, and a valid view.");

        // Ordered runs preserve alpha layers between additive layers.
        const passes = [];
        effect.recipe.emitters.forEach((layer, index) => {
            let pass = passes.at(-1);
            const blend = layer.blend ?? "add";
            if (!pass || pass.blend !== blend) {
                pass = {blend, indexes: [], emitters: []};
                passes.push(pass);
            }
            pass.indexes.push(index);
            pass.emitters.push(layer.name);
        });
        const frameCount = Math.ceil(effect.duration * fps);
        const width = Math.min(columns, frameCount) * size, height = Math.ceil(frameCount / columns) * size;
        if (width > 8192 || height > 8192 || width * height * passes.length > 32 * 1024 * 1024) {
            throw new Error("The atlas exceeds the export budget. Reduce the tile size or frame rate.");
        }
        const tile = document.createElement("canvas");
        tile.width = tile.height = size;
        // Readback canvases keep the bake on the CPU in both the editor and headless Chromium.
        const tileCtx = tile.getContext("2d", {willReadFrequently: true});
        const lens = camera(tile, view, bounds(effect));
        const pivot = lens.project([0, 0, 0]);
        const step = 1 / fps;
        const frames = Array.from({length: frameCount}, (_, i) => ({
            index: i, time_seconds: i * step,
            rect: [(i % columns) * size, Math.floor(i / columns) * size, size, size],
        }));
        const report = {
            schema_version: 1, frame_count: frameCount, frame_duration_seconds: step,
            source_duration_seconds: effect.duration, duration_seconds: frameCount * step,
            view, tile_size: size, pixels_per_unit: lens.scale, pivot_pixels: pivot, passes: [],
        };
        const images = [];
        const atlas = document.createElement("canvas");
        atlas.width = width;
        atlas.height = height;
        const atlasCtx = atlas.getContext("2d", {willReadFrequently: true});
        for (const [index, pass] of passes.entries()) {
            const name = "pass-" + String(index + 1).padStart(2, "0") + "-" + pass.blend;
            const visible = effect.recipe.emitters.map((_, i) => pass.indexes.includes(i));
            atlasCtx.clearRect(0, 0, width, height);
            for (const frame of frames) {
                tileCtx.clearRect(0, 0, size, size);
                draw(tileCtx, effect, frame.time_seconds, lens, visible);
                atlasCtx.drawImage(tile, ...frame.rect.slice(0, 2));
            }
            const image = atlas.toDataURL("image/png");
            if (!image.startsWith("data:image/png;base64,")) throw new Error("The browser could not encode the atlas.");
            const manifest = {
                output: name + ".png", clip: name, width, height, frames,
                duration_seconds: report.duration_seconds, frame_duration_seconds: step,
                pivot_pixels: pivot, blend: pass.blend,
            };
            report.passes.push({blend: pass.blend, emitters: pass.emitters, manifest: name + ".json", atlas: manifest.output});
            images.push({manifest, image: image.split(",", 2)[1]});
        }
        return {report, images};
    }

    function zip(effect, baked) {
        // Store PNGs as-is. They already use DEFLATE inside the PNG format.
        const encoder = new TextEncoder();
        const json = (value) => encoder.encode(JSON.stringify(value, null, 2) + "\n");
        const files = {"effect.json": json(effect.recipe)};
        for (const {manifest, image} of baked.images) {
            const binary = atob(image);
            const bytes = new Uint8Array(binary.length);
            for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
            files[manifest.output] = bytes;
            files[manifest.clip + ".json"] = json(manifest);
        }
        files["flipbook.json"] = json(baked.report);
        const table = Uint32Array.from({length: 256}, (_, i) => {
            for (let bit = 0; bit < 8; bit++) i = (i >>> 1) ^ (i & 1 ? 0xedb88320 : 0);
            return i;
        });
        const parts = [], directory = [];
        let offset = 0, directorySize = 0;
        for (const [filename, data] of Object.entries(files)) {
            const name = encoder.encode(filename);
            let crc = 0xffffffff;
            for (const byte of data) crc = (crc >>> 8) ^ table[(crc ^ byte) & 255];
            crc = (crc ^ 0xffffffff) >>> 0;
            const local = new DataView(new ArrayBuffer(30 + name.length));
            local.setUint32(0, 0x04034b50, true);
            local.setUint16(4, 20, true);
            local.setUint16(12, 33, true); // DOS date: 1980-01-01
            local.setUint32(14, crc, true);
            local.setUint32(18, data.length, true);
            local.setUint32(22, data.length, true);
            local.setUint16(26, name.length, true);
            new Uint8Array(local.buffer).set(name, 30);
            const entry = new DataView(new ArrayBuffer(46 + name.length));
            entry.setUint32(0, 0x02014b50, true);
            entry.setUint16(4, 20, true);
            new Uint8Array(entry.buffer).set(new Uint8Array(local.buffer, 4, 26), 6);
            entry.setUint32(42, offset, true);
            new Uint8Array(entry.buffer).set(name, 46);
            parts.push(local.buffer, data);
            directory.push(entry.buffer);
            offset += local.byteLength + data.length;
            directorySize += entry.byteLength;
        }
        const footer = new DataView(new ArrayBuffer(22));
        footer.setUint32(0, 0x06054b50, true);
        footer.setUint16(8, directory.length, true);
        footer.setUint16(10, directory.length, true);
        footer.setUint32(12, directorySize, true);
        footer.setUint32(16, offset, true);
        return new Blob([...parts, ...directory, footer.buffer], {type: "application/zip"});
    }

    return {bounds, camera, draw, bake, zip, point, updateFlight, appearance};
})();
