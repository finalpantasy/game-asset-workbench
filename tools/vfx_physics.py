"""Analytic free-flight segments with optional friction and bounce at a flat floor."""

import math


MAX_CONTACTS = 8
REST_SPEED = 0.05


def coefficients(drag, age):
    power = drag * age
    if power < 0.001:
        return (age * (1 - power / 2 + power * power / 6),
                age * age * (0.5 - power / 6 + power * power / 24))
    travel = (1 - math.exp(-power)) / drag
    return travel, (age - travel) / drag


def turn_time(speed, gravity, drag):
    return math.log1p(-speed * drag / gravity) / drag if drag else -speed / gravity


def position(origin, velocity, gravity, drag, age):
    travel, fall = coefficients(drag, age)
    return [x + v * travel + g * fall for x, v, g in zip(origin, velocity, gravity)]


def contact_time(height, speed, gravity, drag, remaining, floor):
    if speed > 0:
        if gravity >= 0:
            return None
        low = turn_time(speed, gravity, drag)
    elif speed == 0 and gravity >= 0:
        return None
    else:
        low = 0.0
    high = min(remaining, turn_time(speed, gravity, drag)) if speed < 0 < gravity else remaining
    if high <= low:
        return None

    def y(age):
        travel, fall = coefficients(drag, age)
        return height + speed * travel + gravity * fall

    if height <= floor and low == 0:
        return 0.0
    if y(high) > floor:
        return None
    for _ in range(44):
        center = (low + high) * 0.5
        if y(center) > floor:
            low = center
        else:
            high = center
    return high


def floor_segments(particle, floor):
    height = floor["height"]
    origin = list(particle["origin"])
    origin[1] = max(origin[1], height)
    velocity = list(particle["velocity"])
    gravity, drag = list(particle["gravity"]), particle["drag"]
    age, contacts = 0.0, 0
    flight = []
    while age < particle["life"]:
        if origin[1] == height and velocity[1] == 0 and gravity[1] <= 0:
            gravity[1] = 0.0
        segment = {"age": age, "origin": origin, "velocity": velocity, "gravity_y": gravity[1]}
        if flight and flight[-1]["age"] == age:
            flight[-1] = segment
        else:
            flight.append(segment)
        hit = contact_time(origin[1], velocity[1], gravity[1], drag, particle["life"] - age, height)
        if hit is None or age + hit >= particle["life"]:
            break
        travel, _ = coefficients(drag, hit)
        damping = math.exp(-drag * hit)
        origin = position(origin, velocity, gravity, drag, hit)
        origin[1] = height
        incoming = [v * damping + g * travel for v, g in zip(velocity, gravity)]
        contacts += 1
        rebound = max(0.0, -incoming[1] * floor["restitution"])
        tangent = 1 - floor["friction"]
        if rebound <= REST_SPEED or contacts >= MAX_CONTACTS:
            rebound = 0.0
            gravity[1] = max(0.0, gravity[1])
        velocity = [incoming[0] * tangent, rebound, incoming[2] * tangent]
        age += hit
    return flight, contacts


def position_at(particle, age, vortex=None):
    whole_age = age
    origin, velocity = particle["origin"], particle["velocity"]
    gravity = particle["gravity"]
    for segment in reversed(particle.get("flight", ())):
        if segment["age"] <= age:
            origin, velocity = segment["origin"], segment["velocity"]
            gravity = [gravity[0], segment["gravity_y"], gravity[2]]
            age -= segment["age"]
            break
    result = position(origin, velocity, gravity, particle["drag"], age)
    if not vortex or not vortex["turns"]:
        return result
    decay = vortex["decay"]
    travel = -math.expm1(-decay * whole_age) / decay if decay else whole_age
    radians = math.tau * vortex["turns"] * travel
    cx, cz = vortex["center"]
    dx, dz = result[0] - cx, result[2] - cz
    cosine, sine = math.cos(radians), math.sin(radians)
    return [cx + dx * cosine - dz * sine, result[1], cz + dx * sine + dz * cosine]


def curve_at(keys, progress, fallback):
    if not keys:
        return fallback
    for (left, a), (right, b) in zip(keys, keys[1:]):
        if progress <= right:
            return a + (b - a) * (progress - left) / (right - left)
    return keys[-1][1]


def appearance_at(particle, age, layer):
    progress = min(1, max(0, age / particle["life"]))
    envelope = layer.get("envelope", {})
    size = particle["size"] * curve_at(envelope.get("size"), progress, 1)
    opacity = curve_at(envelope.get("opacity"), progress, (1 - progress) ** 2)
    return size, opacity
