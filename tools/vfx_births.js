"use strict";

const VfxBirths = (() => {
    // The recipes use a uint32 seed and the same 53-bit MT19937 stream as Python.
    // Keep this stream stable so existing JSON rebuilds the same particle births.
    function seededRandom(seed) {
        const state = new Uint32Array(624);
        state[0] = 19650218;
        for (let i = 1; i < state.length; i++) {
            const previous = state[i - 1];
            state[i] = Math.imul(1812433253, previous ^ (previous >>> 30)) + i;
        }
        let i = 1;
        for (let k = 0; k < state.length; k++) {
            const previous = state[i - 1];
            state[i] = (state[i] ^ Math.imul(previous ^ (previous >>> 30), 1664525)) + seed;
            if (++i === state.length) {
                state[0] = state[state.length - 1];
                i = 1;
            }
        }
        for (let k = 1; k < state.length; k++) {
            const previous = state[i - 1];
            state[i] = (state[i] ^ Math.imul(previous ^ (previous >>> 30), 1566083941)) - i;
            if (++i === state.length) {
                state[0] = state[state.length - 1];
                i = 1;
            }
        }
        state[0] = 0x80000000;
        let index = state.length;
        function nextWord() {
            if (index === state.length) {
                for (let i = 0; i < state.length; i++) {
                    const y = (state[i] & 0x80000000) | (state[(i + 1) % 624] & 0x7fffffff);
                    state[i] = state[(i + 397) % 624] ^ (y >>> 1) ^ ((y & 1) ? 0x9908b0df : 0);
                }
                index = 0;
            }
            let y = state[index++];
            y ^= y >>> 11;
            y ^= (y << 7) & 0x9d2c5680;
            y ^= (y << 15) & 0xefc60000;
            y ^= y >>> 18;
            return y >>> 0;
        }
        return () => ((nextWord() >>> 5) * 67108864 + (nextWord() >>> 6)) / 9007199254740992;
    }

    function trackSample(layer, when) {
        if (!layer.track) return [layer.position ?? [0, 0, 0], [0, 0, 0]];
        const i = Math.max(1, layer.track.findIndex(key => key[0] >= when));
        const [t0, ...a] = layer.track[i - 1], [t1, ...b] = layer.track[i];
        const velocity = a.map((value, axis) => (b[axis] - value) / (t1 - t0));
        return [a.map((value, axis) => value + velocity[axis] * (when - t0)), velocity];
    }

    function direction(random) {
        const height = -1 + 2 * random();
        const angle = random() * Math.PI * 2;
        const radius = Math.sqrt(Math.max(0, 1 - height * height));
        return [radius * Math.cos(angle), height, radius * Math.sin(angle)];
    }

    function compile(recipe, particleLimit = 4096) {
        const random = seededRandom(recipe.seed);
        const uniform = ([low, high]) => low + (high - low) * random();
        const particles = [];
        const layers = recipe.emitters.map((layer, index) => {
            const rate = layer.rate ?? 0, burst = layer.burst ?? 0;
            const continuous = Math.ceil(layer.duration * rate);
            if (particles.length + burst + continuous > particleLimit) {
                throw new Error("Limit the effect to " + particleLimit + " emitted particles.");
            }
            const velocity = layer.velocity ?? [0, 0, 0], gravity = layer.gravity ?? [0, 0, 0];
            const drag = layer.drag ?? 0, inherit = layer.inherit_motion ?? 0;
            for (let sample = 0; sample < burst + continuous; sample++) {
                const burstSample = sample < burst;
                const delta = burstSample ? 0 : (sample - burst) / rate;
                if (!burstSample && delta >= layer.duration) continue;
                const birth = (layer.start ?? 0) + delta;
                if (birth >= recipe.duration) throw new Error(layer.name + " emits after the effect ends.");
                const [origin, motion] = trackSample(layer, delta);
                const radius = (layer.radius ?? 0) * random() ** (1 / 3);
                const speed = uniform(layer.speed ?? [0, 0]);
                const spatial = direction(random), travel = direction(random);
                const life = Math.min(uniform(layer.life), recipe.duration - birth);
                particles.push({
                    layer: index, birth, life, size: layer.size, gravity, drag,
                    origin: origin.map((value, axis) => value + spatial[axis] * radius),
                    velocity: velocity.map((value, axis) => value + motion[axis] * inherit + travel[axis] * speed),
                });
            }
            const style = {name: layer.name, style: layer.style ?? "spark", blend: layer.blend ?? "add",
                color: layer.color, trail: layer.trail ?? .037};
            if (layer.vortex) style.vortex = layer.vortex;
            if (layer.envelope) style.envelope = layer.envelope;
            return style;
        });
        if (!particles.length) throw new Error("Set an emission rate or a burst count.");
        const effect = {schema_version: 1, duration: recipe.duration, layers, particles, recipe};
        for (const [index, layer] of recipe.emitters.entries()) {
            if (layer.floor) VfxRender.updateFlight(effect, index);
        }
        return effect;
    }

    return {compile};
})();
