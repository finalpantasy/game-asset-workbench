"use strict";

const VfxRender = (() => {
    const views = {xy: [0, 1], zy: [2, 1], xz: [0, 2]};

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
        if (!segment) return position(particle.origin, particle.velocity, gravity, drag, age);
        return position(segment.origin, segment.velocity, [gravity[0], segment.gravity_y, gravity[2]], drag, age - segment.age);
    }

    function bounds(effect) {
        const low = [Infinity, Infinity, Infinity], high = [-Infinity, -Infinity, -Infinity];
        for (const particle of effect.particles) {
            const layer = effect.recipe.emitters[particle.layer];
            const drag = layer.drag ?? 0, gravity = layer.gravity ?? [0, 0, 0];
            const flight = particle.flight ?? [{age: 0, origin: particle.origin,
                velocity: particle.velocity, gravity_y: gravity[1]}];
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
                        low[axis] = Math.min(low[axis], v - layer.size);
                        high[axis] = Math.max(high[axis], v + layer.size);
                    });
                }
            }
        }
        return [low, high];
    }

    function camera(canvas, view, limits, zoom = 1) {
        const [a, b] = views[view];
        const [low, high] = limits;
        const scale = Math.min(canvas.width * .77 / Math.max(high[a] - low[a], .25),
                               canvas.height * .77 / Math.max(high[b] - low[b], .25)) * zoom;
        const mid = low.map((value, i) => (value + high[i]) / 2);
        return {scale, project: (p) => [canvas.width / 2 + (p[a] - mid[a]) * scale,
                                        canvas.height / 2 - (p[b] - mid[b]) * scale]};
    }

    function colorOf(colors, fraction, alpha) {
        const c = colors.map((color) => [1, 3, 5].map((i) => Number.parseInt(color.slice(i, i + 2), 16)));
        const rgb = c[0].map((value, i) => Math.round(value + (c[1][i] - value) * fraction));
        return "rgba(" + rgb.join(",") + "," + alpha + ")";
    }

    function draw(ctx, effect, time, camera, visible) {
        let active = 0;
        for (const p of effect.particles) {
            const age = time - p.birth;
            if (age < 0 || time >= p.birth + p.life || !visible[p.layer]) continue;
            active++;
            const layer = effect.recipe.emitters[p.layer];
            const progress = age / p.life, opacity = (1 - progress) ** 2;
            const width = Math.max(.5, layer.size * camera.scale);
            const [x, y] = camera.project(point(p, age, layer));
            ctx.globalCompositeOperation = (layer.blend ?? "add") === "add" ? "lighter" : "source-over";
            if ((layer.style ?? "spark") === "spark") {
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
        const tileCtx = tile.getContext("2d");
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
        const atlasCtx = atlas.getContext("2d");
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

    return {bounds, camera, draw, bake, zip, point, updateFlight};
})();
