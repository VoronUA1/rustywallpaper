//! Wallpaper Engine puppet bone physics and scene-level physics options.
//!
//! Spring and rigid bones read their constraints from the `MDLS` bone JSON (`r`/`t`, `se`/`re`,
//! `ge`, `rs`/`rf`/`ri`, `ts`/`tf`/`ti`, `tp`, `la`/`lamin`/`lamax`, `lt`/`ltmax`, and the axis
//! locks). Scene options supply gravity and wind; Wallpaper Engine only feeds scene wind into
//! rope chains, but applying the same noise force to any simulated bone keeps the Physics
//! section visibly useful for capes and hair too.

use serde_json::Value;

/// Scene options Physics section, pre-resolved from `general`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicsSettings {
    /// Gravity direction times strength (`general.gravitydirection` × `gravitystrength`).
    pub gravity: [f32; 3],
    pub wind_enabled: bool,
    pub wind_direction: [f32; 3],
    pub wind_strength: f32,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        Self {
            gravity: [0.0, -1.0, 0.0],
            wind_enabled: false,
            wind_direction: [0.707, 0.707, 0.0],
            wind_strength: 1.0,
        }
    }
}

/// Per-frame inputs for the physics step. `object_world` is the model layer's world matrix.
#[derive(Debug, Clone, Copy)]
pub struct PhysicsFrame {
    pub delta: f32,
    pub time: f32,
    pub object_world: [f32; 16],
    pub projection_width: f32,
    pub settings: PhysicsSettings,
}

#[derive(Debug, Clone, Copy)]
struct State {
    angular_velocity: Quat,
    angles: [f32; 3],
    offset: [f32; 3],
    velocity: [f32; 3],
}

impl State {
    fn new() -> Self {
        Self {
            angular_velocity: Quat::IDENTITY,
            angles: [0.0; 3],
            offset: [0.0; 3],
            velocity: [0.0; 3],
        }
    }
}

#[derive(Debug, Clone)]
struct Constraint {
    spring: bool,
    rigid: bool,
    rotation: bool,
    translation: bool,
    gravity: bool,
    limit_angles: bool,
    limit_torque: bool,
    lock_rotation_x: bool,
    lock_rotation_y: bool,
    lock_rotation_z: bool,
    lock_translation_x: bool,
    lock_translation_y: bool,
    lock_translation_z: bool,
    rotation_stiffness: f32,
    translation_stiffness: f32,
    rotation_friction: f32,
    translation_friction: f32,
    rotation_inertia: f32,
    translation_inertia: f32,
    mass: f32,
    tip: [f32; 3],
    max_distance: f32,
    min_angles: [f32; 3],
    max_angles: [f32; 3],
    max_torque: f32,
}

impl Constraint {
    fn parse(text: &str) -> Option<Self> {
        if text.trim().is_empty() {
            return None;
        }
        let value: Value = serde_json::from_str(text).ok()?;
        let map = value.as_object()?;
        let flag = |key: &str| map.get(key).and_then(Value::as_bool) == Some(true);
        let number = |key: &str| map.get(key).and_then(Value::as_f64).map(|v| v as f32);
        let vector = |key: &str| map.get(key).and_then(Value::as_str).map(parse_vector);
        let spring = flag("se");
        let rigid = flag("re");
        let rotation = flag("r");
        let translation = flag("t");
        if !(rotation || translation) || !(spring || rigid) {
            return None;
        }
        let lock_rotation_x = map.get("rax").and_then(Value::as_bool) == Some(false);
        let lock_rotation_y = map.get("ray").and_then(Value::as_bool) == Some(false);
        let lock_rotation_z = map.get("raz").and_then(Value::as_bool) == Some(false);
        let lock_translation_x = map.get("tax").and_then(Value::as_bool) == Some(false);
        let lock_translation_y = map.get("tay").and_then(Value::as_bool) == Some(false);
        let lock_translation_z = map.get("taz").and_then(Value::as_bool) == Some(false);
        let rotation_inertia = number("ri").map_or(1.0, |v| 1.0 - v / 100.0);
        let translation_inertia = number("ti").map_or(1.0, |v| 1.0 - v / 100.0);
        let min_angles = vector("lamin").unwrap_or([0.0; 3]);
        let max_angles = vector("lamax").unwrap_or([0.0; 3]);
        let tip = vector("tp").unwrap_or([0.0; 3]);
        Some(Self {
            spring,
            rigid,
            rotation,
            translation,
            gravity: flag("ge"),
            limit_angles: flag("la"),
            limit_torque: flag("lt"),
            lock_rotation_x,
            lock_rotation_y,
            lock_rotation_z,
            lock_translation_x,
            lock_translation_y,
            lock_translation_z,
            rotation_stiffness: number("rs").unwrap_or(0.0),
            translation_stiffness: number("ts").unwrap_or(0.0),
            rotation_friction: number("rf").unwrap_or(0.0),
            translation_friction: number("tf").unwrap_or(0.0),
            rotation_inertia,
            translation_inertia,
            mass: number("m").unwrap_or(1000.0),
            tip,
            max_distance: number("tm").unwrap_or(0.0),
            min_angles,
            max_angles,
            max_torque: number("ltmax").unwrap_or(0.0),
        })
    }

    fn is_spring(&self) -> bool {
        self.spring && !self.rigid
    }
}

fn parse_vector(text: &str) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    let mut parts = text.split_whitespace();
    for slot in &mut out {
        if let Some(part) = parts.next() {
            *slot = part.parse::<f32>().unwrap_or(0.0);
        }
    }
    out
}

/// Physics state for every bone in one puppet rig.
#[derive(Debug, Clone)]
pub struct BonePhysics {
    constraints: Vec<Option<Constraint>>,
    states: Vec<State>,
    transforms: Vec<Option<[f32; 16]>>,
    previous_worlds: Vec<Option<[f32; 16]>>,
    frame_advance: bool,
    last_time: f32,
    last_delta: f32,
}

impl BonePhysics {
    /// Builds physics only when at least one bone has a simulated constraint.
    pub fn from_bone_json<'a, I>(bones: I) -> Option<Self>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let constraints: Vec<Option<Constraint>> = bones
            .into_iter()
            .map(|text| Constraint::parse(text))
            .collect();
        if constraints.iter().all(Option::is_none) {
            return None;
        }
        let count = constraints.len();
        Some(Self {
            constraints,
            states: vec![State::new(); count],
            transforms: vec![None; count],
            previous_worlds: vec![None; count],
            frame_advance: false,
            last_time: f32::NAN,
            last_delta: 0.0,
        })
    }

    /// True when any bone has an active spring or rigid constraint.
    pub fn has_any(&self) -> bool {
        self.constraints.iter().any(Option::is_some)
    }

    /// Call once before evaluating all bones for a frame. Repeated calls at the same scene time
    /// (multiple monitor outputs in one paint) reuse the transforms without advancing physics.
    pub fn begin_frame(&mut self, time: f32, delta: f32) -> bool {
        let advance = delta > 0.0
            && (self.last_time.is_nan() || time > self.last_time + 1e-6);
        if advance {
            self.last_time = time;
            self.last_delta = delta;
        }
        self.frame_advance = advance;
        advance
    }

    /// Steps one bone and returns the extra local transform (`model · P`) to apply.
    /// `model` is the posed model-space matrix before this bone's physics.
    pub fn step_bone(
        &mut self,
        index: usize,
        model: [f32; 16],
        frame: &PhysicsFrame,
    ) -> Option<[f32; 16]> {
        let constraint = self.constraints.get(index)?.as_ref()?;
        if !self.frame_advance || index >= self.states.len() {
            return self.transforms.get(index).copied().flatten();
        }
        let world = mul_mat4(&frame.object_world, &model);
        let previous = self.previous_worlds[index].unwrap_or(world);
        let scale = mean_scale(&frame.object_world);
        let transform = step_constraint(
            constraint,
            &mut self.states[index],
            world,
            previous,
            frame,
            scale,
        );
        let final_world = mul_mat4(&world, &transform);
        self.previous_worlds[index] = Some(final_world);
        self.transforms[index] = Some(transform);
        Some(transform)
    }
}

fn mean_scale(m: &[f32; 16]) -> f32 {
    let x = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
    let y = (m[4] * m[4] + m[5] * m[5] + m[6] * m[6]).sqrt();
    let z = (m[8] * m[8] + m[9] * m[9] + m[10] * m[10]).sqrt();
    (x + y + z) / 3.0
}

fn step_constraint(
    c: &Constraint,
    state: &mut State,
    world: [f32; 16],
    previous: [f32; 16],
    frame: &PhysicsFrame,
    scale: f32,
) -> [f32; 16] {
    let basis = mat3_from_mat4(&world);
    let inverse = mat3_inverse(&basis);
    let origin = mat4_translation(&world);
    let previous_origin = mat4_translation(&previous);

    let prev_tip_world = mat4_transform_point(&previous, c.tip);
    let previous_tip = mat3_mul_vec(&inverse, sub(prev_tip_world, origin));
    let rotated_tip = mat3_mul_vec(&euler_matrix(state.angles), c.tip);
    let mut target = add(rotated_tip, mat3_mul_vec(&inverse, state.offset));
    let mut velocity = state.velocity;
    let delta = frame.delta.max(0.0);

    let wind = if frame.settings.wind_enabled {
        wind_force(
            frame.settings,
            origin[0],
            frame.time,
            frame.projection_width,
        )
    } else {
        [0.0; 3]
    };
    let wind_active = frame.settings.wind_enabled;
    if c.rotation && (c.gravity || wind_active) && dot(rotated_tip, rotated_tip) > 1e-8 {
        let mut force_world = [0.0; 3];
        if c.gravity {
            force_world = add(force_world, frame.settings.gravity);
        }
        if wind_active {
            force_world = add(force_world, vscale(wind, 0.35));
        }
        let force = vscale(
            mat3_mul_vec(&inverse, force_world),
            c.mass * scale.max(1e-3),
        );
        let along = unit(rotated_tip);
        target = sub(target, sub(force, vscale(along, dot(along, force))));
        if c.translation && c.gravity {
            velocity = add(
                velocity,
                vscale(frame.settings.gravity, c.mass * delta * 1000.0),
            );
        }
        if c.translation && wind_active {
            velocity = add(
                velocity,
                vscale(wind, c.mass * scale * delta * 1000.0 * 0.35),
            );
        }
    }

    if c.rotation && dot(rotated_tip, rotated_tip) > 1e-8 {
        let target_unit = unit(target);
        let prev_unit = unit(previous_tip);
        let distance = (len(sub(target, previous_tip))).min(delta * 900.0);
        let alignment = quat_alignment(target_unit, prev_unit);
        rotate_constraint(c, state, distance, alignment, delta);
    }
    if c.translation {
        translate_constraint(
            c,
            state,
            velocity,
            sub(origin, previous_origin),
            &world,
            delta,
            scale,
        );
    }

    let rotation = euler_matrix(state.angles);
    let local_offset = mat3_mul_vec(&inverse, state.offset);
    let mut out = [0.0f32; 16];
    for col in 0..3 {
        out[col * 4] = rotation[col * 3];
        out[col * 4 + 1] = rotation[col * 3 + 1];
        out[col * 4 + 2] = rotation[col * 3 + 2];
        out[col * 4 + 3] = 0.0;
    }
    out[12] = local_offset[0];
    out[13] = local_offset[1];
    out[14] = local_offset[2];
    out[15] = 1.0;
    out
}

fn rotate_constraint(
    c: &Constraint,
    state: &mut State,
    distance: f32,
    alignment: Quat,
    delta: f32,
) {
    let spring = c.is_spring();
    let mut velocity = state.angular_velocity;
    let lag_t = (distance * c.rotation_inertia * DEG).clamp(0.0, 1.0);
    velocity = quat_mul(velocity, quat_slerp(Quat::IDENTITY, alignment, lag_t));
    if spring {
        let rest = quat_from_euler(vscale(state.angles, -1.0));
        let stiff = (c.rotation_stiffness * DEG * delta).clamp(0.0, 1.0);
        velocity = quat_mul(velocity, quat_slerp(Quat::IDENTITY, rest, stiff));
    }
    if c.limit_torque {
        velocity = quat_limit_torque(velocity, c.max_torque);
    }
    let step = quat_slerp(
        Quat::IDENTITY,
        velocity,
        (delta / 0.016_666_668).clamp(0.0, 1.0),
    );
    let turn = mat3_mul(&quat_to_mat3(step), &euler_matrix(state.angles));
    let mut angles = euler_angles(&turn);
    let locks = [
        c.lock_rotation_x,
        c.lock_rotation_y,
        c.lock_rotation_z,
    ];
    if spring {
        for axis in 0..3 {
            angles[axis] = if locks[axis] { 0.0 } else { wrap_angle(angles[axis]) };
        }
    }
    if c.limit_angles {
        let unclamped = angles;
        for axis in 0..3 {
            angles[axis] = angles[axis].clamp(c.min_angles[axis], c.max_angles[axis]);
        }
        let excess = sub(unclamped, angles);
        velocity = quat_mul(quat_conjugate(quat_from_euler(excess)), velocity);
    }
    if !spring {
        for axis in 0..3 {
            if locks[axis] {
                angles[axis] = 0.0;
            }
        }
    }
    state.angles = angles;
    state.angular_velocity = quat_slerp(
        velocity,
        Quat::IDENTITY,
        (delta * c.rotation_friction).clamp(0.0, 1.0),
    );
}

fn translate_constraint(
    c: &Constraint,
    state: &mut State,
    velocity: [f32; 3],
    moved: [f32; 3],
    world: &[f32; 16],
    delta: f32,
    scale: f32,
) {
    let mut velocity = velocity;
    let kept = sub(state.offset, vscale(add(state.offset, moved), c.translation_inertia));
    let rigid = c.rigid;
    let mut offset;
    if rigid {
        offset = add(kept, vscale(velocity, delta));
    } else {
        velocity = sub(velocity, vscale(kept, delta * c.translation_stiffness));
        offset = add(kept, vscale(velocity, delta));
    }
    let locks = [
        c.lock_translation_x,
        c.lock_translation_y,
        c.lock_translation_z,
    ];
    for axis in 0..3 {
        if !locks[axis] {
            continue;
        }
        let direction = [world[axis * 4], world[axis * 4 + 1], world[axis * 4 + 2]];
        let denom = dot(direction, direction);
        if denom > 1e-12 {
            offset = sub(offset, vscale(direction, dot(offset, direction) / denom));
        }
    }
    let limit = scale * c.max_distance;
    if limit > 0.0 && dot(offset, offset) > limit * limit {
        offset = vscale(offset, limit / len(offset).max(1e-9));
    }
    velocity = vscale(velocity, 1.0 - (delta * c.translation_friction).min(1.0));
    state.offset = offset;
    state.velocity = velocity;
}

// ---------------------------------------------------------------------------
// Math helpers (column-major matrices, matching the renderer's mat4 layout).
// ---------------------------------------------------------------------------

const DEG: f32 = 0.017_453_292;
const RAD: f32 = 57.295_78;
const NEARLY_ONE: f32 = 0.999_999_88;

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn vscale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}
fn unit(a: [f32; 3]) -> [f32; 3] {
    vscale(a, 1.0 / len(a))
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn mat4_translation(m: &[f32; 16]) -> [f32; 3] {
    [m[12], m[13], m[14]]
}

fn mat4_transform_point(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

fn mat3_from_mat4(m: &[f32; 16]) -> [f32; 9] {
    [
        m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10],
    ]
}

fn mat3_mul_vec(m: &[f32; 9], v: [f32; 3]) -> [f32; 3] {
    [
        m[0] * v[0] + m[3] * v[1] + m[6] * v[2],
        m[1] * v[0] + m[4] * v[1] + m[7] * v[2],
        m[2] * v[0] + m[5] * v[1] + m[8] * v[2],
    ]
}

fn mat3_mul(a: &[f32; 9], b: &[f32; 9]) -> [f32; 9] {
    let mut out = [0.0f32; 9];
    for col in 0..3 {
        for row in 0..3 {
            let mut sum = 0.0f32;
            for k in 0..3 {
                sum += a[k * 3 + row] * b[col * 3 + k];
            }
            out[col * 3 + row] = sum;
        }
    }
    out
}

fn mat3_inverse(m: &[f32; 9]) -> [f32; 9] {
    let a = m[0];
    let b = m[3];
    let c = m[6];
    let d = m[1];
    let e = m[4];
    let f = m[7];
    let g = m[2];
    let h = m[5];
    let i = m[8];
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 {
        return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    }
    let inv = 1.0 / det;
    [
        (e * i - f * h) * inv,
        (c * h - b * i) * inv,
        (b * f - c * e) * inv,
        (f * g - d * i) * inv,
        (a * i - c * g) * inv,
        (c * d - a * f) * inv,
        (d * h - e * g) * inv,
        (b * g - a * h) * inv,
        (a * e - b * d) * inv,
    ]
}

fn euler_matrix(angles: [f32; 3]) -> [f32; 9] {
    let (sx, cx) = angles[0].sin_cos();
    let (sy, cy) = angles[1].sin_cos();
    let (sz, cz) = angles[2].sin_cos();
    [
        cy * cz,
        cy * sz,
        -sy,
        sy * cz * sx - cx * sz,
        sy * sz * sx + cx * cz,
        sx * cy,
        cx * cz * sy + sx * sz,
        cx * sz * sy - sx * cz,
        cx * cy,
    ]
}

fn euler_angles(m: &[f32; 9]) -> [f32; 3] {
    let sy = (-m[2]).clamp(-1.0, 1.0);
    let y = sy.asin();
    let (x, z) = if sy.abs() > 0.999_999 {
        (m[4].atan2(m[8]), 0.0)
    } else {
        (m[5].atan2(m[8]), m[1].atan2(m[0]))
    };
    [x, y, z]
}

fn wrap_angle(angle: f32) -> f32 {
    let two_pi = std::f32::consts::TAU;
    let a = (angle + std::f32::consts::PI).rem_euclid(two_pi) - std::f32::consts::PI;
    if a.is_finite() { a } else { 0.0 }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Quat {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

impl Quat {
    const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };
    fn new(x: f32, y: f32, z: f32, w: f32) -> Self {
        Self { x, y, z, w }
    }
    fn normalize(self) -> Self {
        let l = (self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w).sqrt();
        if l > 0.0 {
            Self::new(self.x / l, self.y / l, self.z / l, self.w / l)
        } else {
            Self::IDENTITY
        }
    }
    fn conjugate(self) -> Self {
        Self::new(-self.x, -self.y, -self.z, self.w)
    }
}

fn quat_conjugate(q: Quat) -> Quat {
    q.conjugate()
}

fn quat_mul(a: Quat, b: Quat) -> Quat {
    Quat::new(
        a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    )
}

fn quat_from_euler(angles: [f32; 3]) -> Quat {
    let h = vscale(angles, 0.5);
    let (sx, cx) = h[0].sin_cos();
    let (sy, cy) = h[1].sin_cos();
    let (sz, cz) = h[2].sin_cos();
    Quat::new(
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
        cx * cy * cz + sx * sy * sz,
    )
}

fn quat_to_mat3(q: Quat) -> [f32; 9] {
    let Quat { x, y, z, w } = q.normalize();
    [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + w * z),
        2.0 * (x * z - w * y),
        2.0 * (x * y - w * z),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + w * x),
        2.0 * (x * z + w * y),
        2.0 * (y * z - w * x),
        1.0 - 2.0 * (x * x + y * y),
    ]
}

fn quat_dot(a: Quat, b: Quat) -> f32 {
    a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w
}

fn quat_slerp(a: Quat, b: Quat, t: f32) -> Quat {
    let mut b = b;
    let mut d = quat_dot(a, b);
    if d < 0.0 {
        b = Quat::new(-b.x, -b.y, -b.z, -b.w);
        d = -d;
    }
    if d > NEARLY_ONE {
        return Quat::new(
            a.x * (1.0 - t) + b.x * t,
            a.y * (1.0 - t) + b.y * t,
            a.z * (1.0 - t) + b.z * t,
            a.w * (1.0 - t) + b.w * t,
        )
        .normalize();
    }
    let angle = d.clamp(-1.0, 1.0).acos();
    let s = angle.sin();
    if s.abs() < 1e-6 {
        return a;
    }
    let wa = ((1.0 - t) * angle).sin() / s;
    let wb = (t * angle).sin() / s;
    Quat::new(
        a.x * wa + b.x * wb,
        a.y * wa + b.y * wb,
        a.z * wa + b.z * wb,
        a.w * wa + b.w * wb,
    )
}

fn quat_alignment(a: [f32; 3], b: [f32; 3]) -> Quat {
    let d = dot(a, b);
    if d >= NEARLY_ONE {
        return Quat::IDENTITY;
    }
    if d < -NEARLY_ONE {
        let mut axis = [-a[1], a[0], 0.0];
        if dot(axis, axis) < 1.192_092_9e-7 {
            axis = [0.0, -a[2], a[1]];
        }
        let l = len(axis).max(1e-9);
        let half = std::f32::consts::FRAC_PI_2;
        let s = half.sin();
        return Quat::new(axis[0] / l * s, axis[1] / l * s, axis[2] / l * s, half.cos());
    }
    let s = (2.0 * (1.0 + d)).sqrt();
    Quat::new(
        cross(a, b)[0] / s,
        cross(a, b)[1] / s,
        cross(a, b)[2] / s,
        s * 0.5,
    )
}

fn quat_limit_torque(q: Quat, degrees_limit: f32) -> Quat {
    if q.w.abs() < 1e-9 {
        return q.normalize();
    }
    let inv_w = 1.0 / q.w;
    let mut imag = [0.0f32; 3];
    for (axis, value) in [q.x, q.y, q.z].into_iter().enumerate() {
        let mut angle = (value * inv_w).atan() * RAD * 2.0;
        angle = angle.min(degrees_limit).max(-degrees_limit);
        imag[axis] = (angle * DEG * 0.5).tan();
    }
    Quat::new(imag[0], imag[1], imag[2], 1.0).normalize()
}

fn mul_mat4(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            let mut sum = 0.0f32;
            for k in 0..4 {
                sum += a[k * 4 + row] * b[col * 4 + k];
            }
            out[col * 4 + row] = sum;
        }
    }
    out
}

/// Wallpaper Engine's noise-driven rope wind force. It is intentionally never opposite to the
/// configured wind direction because the noise's negative half is clipped.
fn wind_force(
    settings: PhysicsSettings,
    x: f32,
    time: f32,
    projection_width: f32,
) -> [f32; 3] {
    let width = if projection_width.abs() > 1e-4 {
        projection_width
    } else {
        1920.0
    };
    let n = simplex_noise(time, x / width * 10.0).max(0.0);
    vscale(settings.wind_direction, n * settings.wind_strength)
}

fn fast_floor(value: f32) -> i32 {
    let truncated = if (-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        value as i32
    } else {
        i32::MIN
    };
    if (truncated as f32) > value {
        truncated.wrapping_sub(1)
    } else {
        truncated
    }
}

fn perm_hash(i: i32) -> u8 {
    PERMUTATION[(i as u8) as usize]
}

fn grad(hash: u8, x: f32, y: f32) -> f32 {
    let h = hash & 0x3f;
    let (u, v) = if h < 4 { (x, y) } else { (y, x) };
    let first = if h & 1 != 0 { -u } else { u };
    let second = if h & 2 != 0 { -2.0 * v } else { 2.0 * v };
    first + second
}

fn simplex_corner(hash: u8, x: f32, y: f32) -> f32 {
    let mut t = 0.5 - x * x - y * y;
    if t < 0.0 {
        return 0.0;
    }
    t *= t;
    t * t * grad(hash, x, y)
}

fn simplex_noise(x: f32, y: f32) -> f32 {
    const F2: f32 = 0.366_025_4;
    const G2: f32 = 0.211_324_87;
    const G2X2: f32 = 0.422_649_74;
    let s = (x + y) * F2;
    let i = fast_floor(x + s);
    let j = fast_floor(y + s);
    let t = (i.wrapping_add(j) as f32) * G2;
    let x0 = x - (i as f32 - t);
    let y0 = y - (j as f32 - t);
    let (i1, j1) = if x0 > y0 { (1, 0) } else { (0, 1) };
    let x1 = x0 - i1 as f32 + G2;
    let y1 = y0 - j1 as f32 + G2;
    let x2 = x0 - 1.0 + G2X2;
    let y2 = y0 - 1.0 + G2X2;
    let gi0 = perm_hash(i.wrapping_add(perm_hash(j) as i32));
    let gi1 = perm_hash(i.wrapping_add(i1).wrapping_add(perm_hash(j.wrapping_add(j1)) as i32));
    let gi2 = perm_hash(i.wrapping_add(1).wrapping_add(perm_hash(j.wrapping_add(1)) as i32));
    let n0 = simplex_corner(gi0, x0, y0);
    let n1 = simplex_corner(gi1, x1, y1);
    let n2 = simplex_corner(gi2, x2, y2);
    (n1 + n0 + n2) * 45.230_652
}

const PERMUTATION: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69,
    142, 8, 99, 37, 240, 21, 10, 23, 190, 6, 148, 247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219,
    203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174, 20, 125, 136, 171, 168, 68, 175,
    74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211, 133, 230,
    220, 105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76,
    132, 187, 208, 89, 18, 169, 200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173,
    186, 3, 64, 52, 217, 226, 250, 124, 123, 5, 202, 38, 147, 118, 126, 255, 82, 85, 212, 207, 206,
    59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213, 119, 248, 152, 2, 44, 154, 163,
    70, 221, 153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232,
    178, 185, 112, 104, 218, 246, 97, 228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162,
    241, 81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31, 181, 199, 106, 157, 184, 84, 204,
    176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205, 93, 222, 114, 67, 29, 24, 72, 243, 141,
    128, 195, 78, 66, 215, 61, 156, 180,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_spring_and_rigid_constraints() {
        let c = Constraint::parse(
            r#"{"r":true,"se":true,"ge":true,"rs":10,"rf":2,"ri":50,"m":20,"tp":"0 100 0","la":true,"lamin":"-30 -30 -30","lamax":"30 30 30"}"#,
        )
        .unwrap();
        assert!(c.is_spring());
        assert!(c.rotation && c.gravity && c.limit_angles);
        assert_eq!(c.mass, 20.0);
        assert_eq!(c.tip, [0.0, 100.0, 0.0]);
        let rigid = Constraint::parse(r#"{"t":true,"re":true,"ts":5,"tf":1}"#).unwrap();
        assert!(!rigid.is_spring());
        assert!(rigid.translation);
        assert!(Constraint::parse(r#"{"r":true}"#).is_none());
    }

    #[test]
    fn wind_never_points_against_its_direction() {
        let settings = PhysicsSettings {
            wind_enabled: true,
            wind_direction: [0.9, 0.1, 0.0],
            wind_strength: 2.0,
            ..Default::default()
        };
        let mut any = false;
        for step in 0..120 {
            let force = wind_force(settings, 960.0, step as f32 * 0.05, 1920.0);
            assert!(dot(force, settings.wind_direction) >= -1e-5);
            if len(force) > 1e-3 {
                any = true;
            }
        }
        assert!(any);
    }

    #[test]
    fn gravity_pulls_a_spring_tip_downwards() {
        let constraint = Constraint::parse(r#"{"r":true,"se":true,"ge":true,"rf":4,"rs":2,"m":20,"tp":"0 0 100"}"#).unwrap();
        let frame = PhysicsFrame {
            delta: 1.0 / 60.0,
            time: 0.0,
            object_world: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
            projection_width: 1920.0,
            settings: PhysicsSettings::default(),
        };
        let identity = frame.object_world;
        let mut state = State::new();
        let mut previous = identity;
        for _ in 0..30 {
            let p = step_constraint(&constraint, &mut state, identity, previous, &frame, 1.0);
            previous = mul_mat4(&identity, &p);
        }
        let rotated_tip = mat3_mul_vec(&euler_matrix(state.angles), constraint.tip);
        assert!(rotated_tip[1] != 0.0, "gravity should rotate the bone");
    }

    #[test]
    fn spring_returns_towards_rest() {
        let constraint = Constraint::parse(r#"{"r":true,"se":true,"rs":30,"rf":8,"ri":50,"m":20,"tp":"0 100 0","la":true,"lamin":"-0.8 -0.8 -0.8","lamax":"0.8 0.8 0.8"}"#).unwrap();
        let frame = PhysicsFrame {
            delta: 1.0 / 60.0,
            time: 0.0,
            object_world: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ],
            projection_width: 1920.0,
            settings: PhysicsSettings::default(),
        };
        let mut state = State::new();
        state.angles[2] = 0.4;
        let posed = frame.object_world;
        let mut previous = posed;
        for _ in 0..240 {
            let p = step_constraint(&constraint, &mut state, posed, previous, &frame, 1.0);
            previous = mul_mat4(&posed, &p);
        }
        assert!(state.angles[2].abs() < 0.1, "spring should settle: {}", state.angles[2]);
    }
}
