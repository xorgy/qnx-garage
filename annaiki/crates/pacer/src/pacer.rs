//! Just-in-time frame pacing, ported from Allegiance's `CFramePacer`.
//!
//! Schedules frames just in time for the display. Every frame starts the same
//! time, the budget, before the vblank it aims at, so it reads input at a
//! consistent point relative to the display. Times are nanoseconds on the clock
//! the display reports presentation times in.
//!
//! The budget and the step, how far apart frames are shown, come from replaying
//! the recent frames' CPU and GPU times through a queue: a frame's CPU work
//! starts when asked or once the previous frame's is done, and its GPU work once
//! it's submitted and the previous frame's is done. A frame's lead, from its
//! asked-for start to ready, includes any delay the frames before it pass on.
//! The budget is the largest lead of the last few seconds plus the latch
//! requirement, so frames with a costly update are covered like any other.
//!
//! The step is the shortest that covers the frames' average cost and at which
//! the frames since it last changed fit the deepest lead the display queue
//! allows, past the display's own lead, but for a couple of episodes of misses. Misses close together are one
//! episode, so a burst of slow frames, which misses at any step, doesn't lower
//! the frame rate, while misses that recur do. Frames that actually missed
//! taking longer than the deepest lead count too, since the replay is only a
//! model; frames that missed only for a budget that hadn't yet seen one so long
//! don't, since the budget grows to cover them, nor do frames the display showed
//! late though they were ready. A shorter step is tried once the latest frames
//! fit it with no misses and a step to spare, and less often each time it
//! fails. Every span is a time rather than a number of frames, so the rules
//! don't change with the frame rate.
//!
//! The latch requirement, how far ahead of a vblank the display needs a frame
//! beyond its known lead, rises when two frames miss close together: a fixed
//! amount, or enough to cover the missed frames that were ready as early as it
//! asked. A missed frame's lead is the budget chosen here, so feeding that back
//! would chase its own output; how early a frame was ready isn't. The
//! requirement decays after a long clean run, and less often each time that
//! brings misses back. Past most of a refresh beyond the known lead, frames are
//! as early as plain FIFO queues them, so it rises no further.
//!
//! Deadlines sit on a grid extrapolated by the refresh period from the last
//! presentation, so they drift from the vblanks by a fraction of a refresh.
//! Snapping to the grid tolerates a quarter refresh; rounding strictly up would
//! skip a vblank whenever a grid point lands just past the earliest feasible
//! time.
//!
//! A fixed display may show frames whole refreshes after the vblank that
//! latched them, however early they were ready. Frames ready further ahead than
//! any latch requirement asks, yet shown whole refreshes late, mean that delay;
//! a frame shown sooner than it means less. Deadlines and the grid stay on the
//! vblanks that latch frames, and only when frames are expected on screen moves.
//!
//! A variable refresh shows a frame when asked, at least a refresh after the
//! previous one, so the step is any multiple of a sixteenth of a refresh and
//! deadlines aren't snapped. Frames ask to be shown the display's measured
//! delay before their deadline. Where the display doesn't say which refresh it
//! has, frames shown between vblanks mean it's variable, and frames ready in
//! time but shown late mean it's fixed.

const MS: u64 = 1_000_000;
/// How long frames are measured before pacing, to have seen a scene start.
const MEASURE_BEFORE_PACING: u64 = 1000 * MS;
/// How far back the budget looks: enough to have seen a costly frame.
const BUDGET_SPAN: u64 = 3000 * MS;
/// How many intervals before its deadline, beyond the display's own lead, a
/// frame may start, which is how deep frames queue for the display.
const MAX_LEAD_INTERVALS: u64 = 3;
/// Episodes of misses a step may have in a budget span.
const MAX_MISSES: u32 = 2;
/// A miss this soon after the one before belongs to its episode, which lasts
/// this long at most. Misses that go on for a budget span make many episodes;
/// a burst makes one or two.
const EPISODE_GAP: u64 = 100 * MS;
const EPISODE_LENGTH: u64 = 250 * MS;
/// How long to keep a step, and to have it fit, before trying a shorter one,
/// and the most times that to wait after a try failed.
const STEP_UP_SPAN: u64 = 1000 * MS;
const MAX_STEP_UP_BACKOFF: u32 = 8;
/// How long after a miss it's forgotten.
const MISS_MEMORY: u64 = 400 * MS;
/// Frames shown late though early enough, close together, that mean the
/// display's delay is longer.
const DELAY_EVIDENCE: u32 = 4;
// An on-demand frame wanted this long after the last frame presented starts
// cold: while the app sat idle, clocks wound down and caches went stale, so it
// costs several times what a frame in a run does. Cold frames are budgeted on
// their own, from the last few of them over a while, rather than through the
// replay, where one per pause would set the lead for every frame in between.
const COLD_IDLE: u64 = 20 * MS;
const COLD_SAMPLES: usize = 16;
const COLD_SPAN: u64 = 30_000 * MS;
/// How long on time the latch requirement takes to decay a step, and the most
/// times that to wait after a decay brought misses.
const LATCH_DECAY: u64 = 3000 * MS;
const MAX_DECAY_BACKOFF: u32 = 8;

/// Enough frames for the longest span the pacer looks back over, at the
/// highest frame rates.
const COSTS: usize = 1024;
const PERIOD_SAMPLES: usize = 32;
const FRAMES: usize = 16;
const MAX_INTERVAL: u32 = 8;
const VARIABLE_STEPS_PER_REFRESH: u32 = 16;
const OFFSET_SAMPLES: usize = 32;

fn before(time: u64, span: u64) -> u64 {
    time.saturating_sub(span)
}

/// Return the least of `lo..=hi` that `fits`, or `hi` if none does. Whatever
/// fits, anything larger fits too.
fn least(mut lo: u32, mut hi: u32, fits: impl Fn(u32) -> bool) -> u32 {
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if fits(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RefreshMode {
    #[default]
    Unknown,
    Fixed,
    Variable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Schedule {
    /// When the frame should start and the vblank it aims at, both 0 when
    /// there's nothing to lock to yet.
    pub start: u64,
    pub deadline: u64,
    /// When to ask the display to show the frame, and whether it should round
    /// that to the nearest refresh.
    pub target: u64,
    pub nearest_refresh: bool,
}

#[derive(Clone, Copy, Default)]
struct Frame {
    id: u64,
    /// When asked to start, or when the previous frame presented if later.
    /// Starting after that, as a thread that wakes late does, counts as CPU
    /// time.
    startable: u64,
    start: u64,
    deadline: u64,
    target: u64,
    presented: u64,
    ready: u64,
    missed: bool,
    /// Whether it started cold, after the app sat idle.
    cold: bool,
}

#[derive(Clone, Copy, Default)]
struct Cost {
    /// When the frame presented.
    time: u64,
    /// From when the frame could start to its present.
    cpu: u64,
    /// From when the GPU could start on the frame to when it was ready.
    gpu: u64,
    /// Whether it missed its vblank taking longer than the deepest lead.
    too_long: bool,
}

#[derive(Clone, Copy)]
struct Ring<T: Copy + Default, const N: usize> {
    values: [T; N],
    size: usize,
    next: usize,
}

impl<T: Copy + Default, const N: usize> Default for Ring<T, N> {
    fn default() -> Self {
        Self { values: [T::default(); N], size: 0, next: 0 }
    }
}

impl<T: Copy + Default, const N: usize> Ring<T, N> {
    fn push(&mut self, value: T) {
        self.values[self.next] = value;
        self.next = (self.next + 1) % N;
        self.size = (self.size + 1).min(N);
    }
    /// Return the `i`-th oldest value.
    fn at(&self, i: usize) -> &T {
        &self.values[(self.next + N - self.size + i) % N]
    }
}

/// Counts misses by episode: misses close together are one.
#[derive(Clone, Copy, Default)]
struct Episodes {
    count: u32,
    first: u64,
    last: u64,
}

impl Episodes {
    /// Record a miss of the frame presented at `time`.
    fn add(&mut self, time: u64) {
        if self.count == 0 || time > self.last + EPISODE_GAP || time >= self.first + EPISODE_LENGTH {
            self.count += 1;
            self.first = time;
        }
        self.last = time;
    }
}

struct Replay {
    /// The largest and the median lead of the frames that fit, plus the latch
    /// requirement.
    budget: u64,
    typical: u64,
    misses: Episodes,
    keeps_up: bool,
}

pub struct FramePacer {
    period: u64,
    period_given: bool,
    mode: RefreshMode,
    variable: bool,
    /// Evidence for the other refresh mode, and when it was last seen.
    suggestions: u32,
    last_suggestion: u64,
    /// How long after the time asked for the display shows a frame.
    offsets: Ring<u64, OFFSET_SAMPLES>,
    display_offset: u64,
    /// How long after the vblank that latches a frame a fixed refresh shows
    /// it, whole refreshes; frames since that showed it longer, the fewest
    /// refreshes more they showed, and when the last was.
    delay: u64,
    longer: u32,
    longer_by: u64,
    last_longer: u64,
    presentation_lead: u64,
    every_presentation_reported: bool,
    gpu_completion_measured: bool,
    /// Intervals between presentations, to estimate an unknown period.
    last_displayed: u64,
    last_displayed_id: u64,
    deltas: Ring<u64, PERIOD_SAMPLES>,

    frames: [Frame; FRAMES],
    costs: Box<Ring<Cost, COSTS>>,
    last_ready: u64,
    last_presented: u64,

    anchor: u64,
    /// The latest deadline taken by a started frame or by a late present.
    consumed: u64,
    /// The latest frame whose vblank is known or estimated, and that vblank.
    taken_id: u64,
    taken_vblank: u64,

    /// The step in sixteenths of a refresh for a variable refresh, in
    /// refreshes otherwise.
    steps: u32,
    /// When the step last changed; whether it was shortened then and hasn't
    /// held since; and how many times the least to wait before shortening it
    /// again.
    step_since: u64,
    trying: bool,
    step_up_backoff: u32,
    latch: u64,
    budget: u64,
    typical: u64,
    /// Misses since the latch last rose, the most latch they showed too
    /// little, when the last one was, and when the latch last decayed.
    recent_misses: u32,
    recent_short: u64,
    last_miss: u64,
    last_decay: u64,
    /// Whether the latch decayed with no miss since, and how many decay
    /// spans to wait before the next.
    decayed: bool,
    decay_backoff: u32,
    misses: u64,
    /// When cold frames presented and their leads, from when each was wanted
    /// to when it was ready.
    cold_leads: Ring<(u64, u64), COLD_SAMPLES>,
}

impl Default for FramePacer {
    fn default() -> Self {
        Self::new()
    }
}

impl FramePacer {
    pub fn new() -> Self {
        Self {
            period: 0,
            period_given: false,
            mode: RefreshMode::Unknown,
            variable: false,
            suggestions: 0,
            last_suggestion: 0,
            offsets: Ring::default(),
            display_offset: 0,
            delay: 0,
            longer: 0,
            longer_by: 0,
            last_longer: 0,
            presentation_lead: 0,
            every_presentation_reported: true,
            gpu_completion_measured: false,
            last_displayed: 0,
            last_displayed_id: 0,
            deltas: Ring::default(),
            frames: [Frame::default(); FRAMES],
            cold_leads: Ring::default(),
            costs: Box::default(),
            last_ready: 0,
            last_presented: 0,
            anchor: 0,
            consumed: 0,
            taken_id: 0,
            taken_vblank: 0,
            steps: 1,
            step_since: 0,
            trying: false,
            step_up_backoff: 1,
            latch: 0,
            budget: 0,
            typical: 0,
            recent_misses: 0,
            recent_short: 0,
            last_miss: 0,
            last_decay: 0,
            decayed: false,
            decay_backoff: 1,
            misses: 0,
        }
    }

    /// Set the refresh period, the shortest for a variable refresh, or 0 for
    /// none. Without it the period is estimated from presentation times.
    pub fn set_refresh_period(&mut self, period: u64, mode: RefreshMode) {
        self.period_given = true;
        self.mode = mode;
        if mode != RefreshMode::Unknown && (mode == RefreshMode::Variable) != self.variable {
            self.set_variable(mode == RefreshMode::Variable, self.step_since);
        }
        if period == self.period {
            return;
        }
        self.period = period;
        self.latch = 0;
    }

    /// Set whether every frame's presentation time is reported, or only those
    /// of frames shown while their presentation is waited for. In the latter
    /// case frames are paced only while each starts after the previous one is
    /// shown, since only then is that presentation seen.
    pub fn set_every_presentation_reported(&mut self, reported: bool) {
        self.every_presentation_reported = reported;
    }

    /// A known composition interval is display pipeline lead, not CPU/GPU work.
    /// Keep it separate from the learned latch margin and throughput decisions.
    pub fn set_presentation_lead(&mut self, lead: u64) {
        self.presentation_lead = lead;
    }

    pub fn presentation_lead(&self) -> u64 {
        self.presentation_lead
    }

    /// Retain the measured-cost policy when a refresh update resets the margin.
    pub fn set_gpu_completion_measured(&mut self, measured: bool) {
        if self.gpu_completion_measured == measured {
            return;
        }
        self.gpu_completion_measured = measured;
        self.latch = 0;
    }

    pub fn refresh_period(&self) -> u64 {
        self.period
    }
    pub fn is_refresh_variable(&self) -> bool {
        self.variable
    }
    /// How far apart frames are shown.
    pub fn step(&self) -> u64 {
        self.step_time(self.steps)
    }
    pub fn misses(&self) -> u64 {
        self.misses
    }
    /// The current budget: how long before its deadline a frame starts.
    pub fn budget(&self) -> u64 {
        self.budget
    }
    /// The current latch requirement.
    pub fn latch(&self) -> u64 {
        self.latch
    }
    /// How long after its deadline a frame is shown.
    pub fn display_delay(&self) -> u64 {
        self.delay
    }

    /// The last vblank known to have latched a frame.
    fn grid(&self) -> u64 {
        self.anchor.saturating_sub(self.delay)
    }

    fn steps_per_refresh(&self) -> u32 {
        if self.variable { VARIABLE_STEPS_PER_REFRESH } else { 1 }
    }
    fn step_time(&self, steps: u32) -> u64 {
        steps as u64 * self.period / self.steps_per_refresh() as u64
    }
    /// How long after its vblank a frame is shown late.
    fn late_after(&self) -> u64 {
        if self.variable { self.period / 4 } else { self.period / 2 }
    }

    /// Return when the next frame should start and the vblank it aims at.
    pub fn schedule(&mut self, now: u64) -> Schedule {
        self.schedule_with(now, None)
    }

    /// [`Self::schedule`] for a frame that only just became wanted, after the
    /// app sat idle. It aims at the first vblank a frame taking the whole
    /// budget would make: nothing is queued to keep the display busy, so
    /// gambling on the nearer vblank only risks a miss for no gain.
    pub fn schedule_on_demand(&mut self, now: u64, available: u64) -> Schedule {
        self.schedule_with(now, Some(available))
    }

    /// Whether a frame wanted at `available` starts cold.
    fn is_cold(&self, available: u64) -> bool {
        available != 0 && self.last_presented != 0 && available > self.last_presented + COLD_IDLE
    }

    /// The budget for a cold frame: the longest lead of the recent cold
    /// frames plus the latch requirement, or the usual budget before any.
    fn cold_budget(&self, now: u64) -> u64 {
        let since = before(now, COLD_SPAN);
        let longest = (0..self.cold_leads.size)
            .map(|i| *self.cold_leads.at(i))
            .filter(|&(time, _)| time >= since)
            .map(|(_, lead)| lead)
            .max();
        match longest {
            Some(lead) => (lead + self.latch + self.presentation_lead).max(self.budget),
            None => self.budget,
        }
    }

    fn schedule_with(&mut self, now: u64, available: Option<u64>) -> Schedule {
        let on_demand = available.is_some();
        let mut schedule = Schedule::default();
        if self.period == 0
            || self.anchor == 0
            || self.costs.size == 0
            || self.costs.at(0).time > before(now, MEASURE_BEFORE_PACING)
        {
            return schedule;
        }
        // Unless the GPU's finishing is reported, the requirement covers it too.
        if self.latch == 0 {
            self.latch = if self.gpu_completion_measured {
                self.period / 32
            } else if self.every_presentation_reported {
                self.period / 4
            } else {
                self.period / 2
            };
        }

        self.choose_step(now);
        let step = self.step();
        if !self.every_presentation_reported && self.budget > step {
            return schedule;
        }

        // Aim at the first vblank the frame can make and no other frame has
        // taken: each frame presented but not yet shown takes one after the
        // last presentation. A frame starting late aims at the vblank a typical
        // frame would make rather than skip one.
        let pending = self.frames.iter().filter(|f| f.presented != 0).count() as u64;
        let budget = match available {
            Some(a) if self.is_cold(a) => self.cold_budget(now),
            _ => self.budget,
        };
        let lead = if on_demand { budget } else { self.typical };
        let earliest = (now + lead)
            .max(self.consumed + step)
            .max(self.grid() + (pending + 1) * self.period);
        if self.variable {
            schedule.deadline = earliest;
            schedule.target = earliest - self.display_offset;
        } else {
            // Snapping to the grid tolerates its drift. A frame that waited
            // on input has no margin to spend on that, so it tolerates less.
            let tolerance = if on_demand { self.period / 16 } else { self.period / 4 };
            let from = earliest - tolerance;
            let grid = self.grid();
            let refreshes = if from > grid { (from - grid).div_ceil(self.period) } else { 1 };
            schedule.deadline = grid + refreshes.max(1) * self.period;
            schedule.target = schedule.deadline;
            schedule.nearest_refresh = true;
        }
        schedule.start = schedule.deadline.saturating_sub(budget);
        schedule
    }

    /// Return the index of the oldest frame presented at or after `time`.
    fn first_since(&self, time: u64) -> usize {
        let mut first = self.costs.size;
        while first > 0 && self.costs.at(first - 1).time >= time {
            first -= 1;
        }
        first
    }

    /// Replay the frames presented since `since` at a step of `step`.
    fn replay(&self, step: u64, since: u64) -> Replay {
        let deepest = MAX_LEAD_INTERVALS * step;
        let mut leads = [0u64; COSTS];
        let mut fitting = 0usize;
        let mut misses = Episodes::default();
        // Relative to when the first frame was asked to start.
        let mut asked = 0u64;
        let (mut cpu_free, mut gpu_free, mut cpu_total, mut gpu_total) = (0u64, 0u64, 0u64, 0u64);
        let first = self.first_since(since);
        for i in first..self.costs.size {
            let cost = self.costs.at(i);
            cpu_total += cost.cpu.min(deepest);
            gpu_total += cost.gpu.min(deepest);
            cpu_free = asked.max(cpu_free) + cost.cpu;
            gpu_free = cpu_free.max(gpu_free) + cost.gpu;
            // Unsigned wrapping, as in the original: after a miss `asked` may
            // briefly sit a step below zero.
            let lead = gpu_free.wrapping_sub(asked);
            if lead + self.latch <= deepest {
                leads[fitting] = lead;
                fitting += 1;
            } else {
                misses.add(cost.time);
                // The schedule aims the frames after a miss at later vblanks
                // rather than queue them behind it.
                asked = gpu_free.wrapping_sub(step);
            }
            asked = asked.wrapping_add(step);
        }
        // A step shorter than the frames' average cost queues them ever deeper,
        // which misses every so often however deep the queue. Over less than an
        // episode, that's a burst, and a frame longer than the deepest lead
        // misses at any step.
        let frames = (self.costs.size - first) as u64;
        let keeps_up = frames == 0
            || self.costs.at(self.costs.size - 1).time < self.costs.at(first).time + EPISODE_LENGTH
            || cpu_total.max(gpu_total) <= frames * step;
        if fitting == 0 {
            let budget = deepest + self.presentation_lead;
            return Replay { budget, typical: budget, misses, keeps_up };
        }
        let leads = &mut leads[..fitting];
        let extra = self.latch + self.presentation_lead;
        let budget = leads.iter().copied().max().unwrap_or(0) + extra;
        let (_, median, _) = leads.select_nth_unstable(fitting / 2);
        let typical = *median + extra;
        Replay { budget, typical, misses, keeps_up }
    }

    fn count_misses(&self, since: u64) -> u32 {
        let mut misses = Episodes::default();
        for i in self.first_since(since)..self.costs.size {
            let cost = self.costs.at(i);
            if cost.too_long {
                misses.add(cost.time);
            }
        }
        misses.count
    }

    fn choose_step(&mut self, now: u64) {
        let shortest = self.steps_per_refresh();
        let longest = MAX_INTERVAL * shortest;
        // The frames since the last change decide the step, so that the load
        // that changed it doesn't hold it after it's gone.
        let since = self.step_since.max(before(now, BUDGET_SPAN));
        let fits = |steps: u32| {
            let replay = self.replay(self.step_time(steps), since);
            replay.keeps_up && replay.misses.count <= MAX_MISSES
        };
        if self.steps < longest && (!fits(self.steps) || self.count_misses(since) > MAX_MISSES) {
            self.steps = least(self.steps + 1, longest, fits);
            if self.trying {
                self.step_up_backoff = (self.step_up_backoff * 2).min(MAX_STEP_UP_BACKOFF);
            }
            self.trying = false;
            self.step_since = now;
        } else if self.trying && now >= self.step_since + BUDGET_SPAN {
            self.trying = false;
            self.step_up_backoff = 1;
        } else if self.steps > shortest
            && now >= self.step_since + self.step_up_backoff as u64 * STEP_UP_SPAN
        {
            let recent = before(now, STEP_UP_SPAN);
            let fits_faster = |steps: u32| {
                let step = self.step_time(steps);
                let replay = self.replay(step, recent);
                replay.keeps_up
                    && replay.misses.count == 0
                    && replay.budget - self.presentation_lead + step <= MAX_LEAD_INTERVALS * step
            };
            if fits_faster(self.steps - 1) {
                self.steps = least(shortest, self.steps - 1, fits_faster);
                self.trying = true;
                self.step_since = now;
            }
        }
        // Every frame of the span, before and since a change, sets the budget.
        let window = self.replay(self.step(), before(now, BUDGET_SPAN));
        self.budget = window.budget;
        self.typical = window.typical.min(window.budget);
    }

    /// Record that frame `id` started at `time` on `schedule`.
    pub fn on_frame_started(&mut self, id: u64, time: u64, schedule: &Schedule) {
        self.on_frame_started_after(id, time, schedule, 0);
    }

    /// Record that frame `id` started at `time` on `schedule`, having had
    /// anything to show only since `available`. An app that draws on demand
    /// sleeps until there's something new; starting after the schedule's
    /// start for that reason is idle time, not work, and mustn't grow the
    /// budget the way a thread waking late does.
    pub fn on_frame_started_after(&mut self, id: u64, time: u64, schedule: &Schedule, available: u64) {
        let startable =
            if schedule.deadline != 0 { schedule.start.max(self.last_presented).max(available) } else { time };
        self.frames[id as usize % FRAMES] = Frame {
            id,
            startable: startable.min(time),
            start: time,
            cold: self.is_cold(available),
            deadline: schedule.deadline,
            target: schedule.target,
            ..Frame::default()
        };
        self.consumed = self.consumed.max(schedule.deadline);
    }

    /// Record that the frame's CPU work ended with its present at `time`.
    pub fn on_frame_presented(&mut self, id: u64, time: u64) {
        let frame = &mut self.frames[id as usize % FRAMES];
        if frame.id == id {
            frame.presented = time;
        }
        self.last_presented = self.last_presented.max(time);
    }

    /// Record that the GPU finished the frame at `time`, where that's known.
    /// Call before `on_frame_displayed` for the same frame.
    pub fn on_frame_ready(&mut self, id: u64, time: u64) {
        let frame = &mut self.frames[id as usize % FRAMES];
        if frame.id == id {
            frame.ready = time;
        }
    }

    /// Record that the frame reached the display at `time`, or 0 when the
    /// time isn't known.
    pub fn on_frame_displayed(&mut self, id: u64, time: u64) {
        let slot = id as usize % FRAMES;
        let tracked = self.frames[slot].id == id;
        // A frame is ready after it's presented and before it's shown; a time
        // outside that is on a miscalibrated clock, and one with no time shown
        // to check it against may be.
        {
            let frame = &mut self.frames[slot];
            if tracked && frame.ready != 0 && (frame.ready < frame.presented || time == 0 || frame.ready > time) {
                frame.ready = 0;
            }
        }
        let frame = self.frames[slot];
        if tracked && frame.start != 0 && frame.presented >= frame.start {
            // The GPU starts on the frame once it's submitted and the previous
            // frame is done.
            let gpu_start = frame.presented.max(self.last_ready);
            let mut cost = Cost {
                time: frame.presented,
                cpu: frame.presented - frame.startable,
                gpu: frame.ready.saturating_sub(gpu_start),
                too_long: false,
            };
            if time != 0 {
                cost.too_long = self.judge(&frame, time);
            }
            if frame.cold {
                let done = if frame.ready != 0 { frame.ready } else { frame.presented };
                self.cold_leads.push((frame.presented, done.saturating_sub(frame.startable)));
            } else {
                self.costs.push(cost);
            }
        }
        if tracked && frame.ready != 0 {
            self.last_ready = frame.ready;
        }
        if time != 0 {
            self.estimate_period(id, time);
            self.anchor = self.anchor.max(time);
        }
        if tracked {
            self.frames[slot] = Frame::default();
        }
    }

    fn estimate_period(&mut self, id: u64, displayed: u64) {
        let consecutive = id == self.last_displayed_id + 1
            && displayed > self.last_displayed
            && self.last_displayed != 0;
        let delta = if consecutive { displayed - self.last_displayed } else { 0 };
        self.last_displayed = displayed;
        self.last_displayed_id = id;
        if self.period_given || delta == 0 {
            return;
        }
        if self.period == 0 {
            // Unpaced frames at least as fast as the display land a refresh
            // apart; a low quantile of the intervals is robust to the rest.
            self.deltas.push(delta);
            if self.deltas.size == PERIOD_SAMPLES {
                let mut sorted = self.deltas.values;
                sorted.sort_unstable();
                self.period = sorted[PERIOD_SAMPLES / 4];
            }
            return;
        }
        // Follow the period slowly from intervals of a few refreshes.
        let refreshes = (delta + self.period / 2) / self.period;
        if refreshes == 0 || refreshes > 4 {
            return;
        }
        let error = (delta / refreshes) as i64 - self.period as i64;
        self.period = (self.period as i64 + error / 32) as u64;
    }

    /// Return the time after which the frame not being shown means it missed
    /// its vblank, or 0 when that isn't known or already recorded.
    pub fn overdue_time(&self, id: u64) -> u64 {
        let frame = &self.frames[id as usize % FRAMES];
        if frame.id != id || frame.missed || frame.deadline == 0 || self.period == 0 {
            return 0;
        }
        self.expected_vblank(frame) + self.delay + self.late_after()
    }

    /// Record that the frame wasn't shown by `time`.
    pub fn on_frame_not_shown_by(&mut self, id: u64, time: u64) {
        let overdue = self.overdue_time(id);
        if overdue == 0 || time <= overdue {
            return;
        }
        let slot = id as usize % FRAMES;
        self.frames[slot].missed = true;
        self.count_miss(time, 0);
        // It takes a vblank no earlier than the first after that, or for a
        // variable refresh, no earlier than a refresh after the one it missed.
        if self.variable {
            let vblank = time.max(self.expected_vblank(&self.frames[slot]) + self.period);
            self.take(id, vblank);
            return;
        }
        let refreshes =
            if time > self.anchor { (time - self.anchor).div_ceil(self.period) } else { 0 };
        self.take(id, self.grid() + refreshes * self.period);
    }

    /// Return the earliest vblank the frame could be shown at, given the
    /// vblanks earlier frames took.
    fn expected_vblank(&self, frame: &Frame) -> u64 {
        if self.taken_id == 0 || frame.id <= self.taken_id {
            return frame.deadline;
        }
        frame.deadline.max(self.taken_vblank + (frame.id - self.taken_id) * self.period)
    }

    /// Record that frame `id` took `vblank`, and the frames after it later ones.
    fn take(&mut self, id: u64, vblank: u64) {
        if id < self.taken_id {
            return;
        }
        self.taken_id = id;
        self.taken_vblank = vblank;
        // In order, each frame started after it takes a later vblank.
        let after = self.frames.iter().filter(|f| f.id > id).count() as u64;
        self.consumed = self.consumed.max(vblank + after * self.period);
    }

    /// Record a miss at `time` of a frame that `short` more latch would have
    /// covered, or 0 when that isn't known.
    fn count_miss(&mut self, time: u64, short: u64) {
        // One late frame is jitter; two close together mean the display needs
        // frames earlier, at least as early as the later of them was ready.
        // Unless the GPU's finishing is reported, the requirement covers its
        // variation too, so every miss counts.
        self.misses += 1;
        if time > self.last_miss + MISS_MEMORY {
            self.recent_misses = 0;
            self.recent_short = 0;
        }
        self.last_miss = time;
        self.last_decay = time;
        if self.decayed {
            self.decayed = false;
            self.decay_backoff = (self.decay_backoff * 2).min(MAX_DECAY_BACKOFF);
        }
        self.recent_misses += 1;
        self.recent_short = self.recent_short.max(short);
        if self.recent_misses >= if self.every_presentation_reported { 2 } else { 1 } {
            let latch = (self.latch + self.period / 32).max(self.recent_short + self.period / 32);
            self.latch = latch.min(self.max_latch());
            self.recent_misses = 0;
            self.recent_short = 0;
        }
    }

    /// The most the latch rises to: past a refresh beyond the display's own
    /// lead, frames would be as early as plain FIFO queues them.
    fn max_latch(&self) -> u64 {
        self.presentation_lead + self.period * 3 / 4
    }

    /// Record evidence at `time` that the refresh is `variable`, and switch to
    /// it on enough.
    fn suggest(&mut self, variable: bool, time: u64) {
        if time > self.last_suggestion + BUDGET_SPAN {
            self.suggestions = 0;
        }
        self.last_suggestion = time;
        self.suggestions += 1;
        if self.suggestions >= 2 {
            self.set_variable(variable, time);
        }
    }

    fn set_variable(&mut self, variable: bool, time: u64) {
        self.steps = if variable {
            self.steps * VARIABLE_STEPS_PER_REFRESH
        } else {
            self.steps.div_ceil(VARIABLE_STEPS_PER_REFRESH)
        };
        self.variable = variable;
        self.suggestions = 0;
        self.offsets = Ring::default();
        self.display_offset = 0;
        self.trying = false;
        self.step_up_backoff = 1;
        self.step_since = time;
        self.set_delay(0);
    }

    /// Learn from a fixed refresh's frame shown at `displayed` how long after
    /// its vblank the display shows a frame.
    fn observe_delay(&mut self, frame: &Frame, displayed: u64) {
        let tolerance = self.period / 4;
        // No frame is shown before its deadline, so one shown sooner than the
        // delay allows means a shorter one.
        if displayed + tolerance < frame.deadline + self.delay {
            let refreshes = (displayed.saturating_sub(frame.deadline) + self.period / 2) / self.period;
            self.set_delay(refreshes * self.period);
            return;
        }
        // Late by whole refreshes though ready earlier than any latch
        // requirement asks: the display's delay, not the frame's.
        let expected = self.expected_vblank(frame);
        let late = displayed.saturating_sub(expected + self.delay);
        let refreshes = (late + self.period / 2) / self.period;
        let early = frame.ready != 0 && frame.ready + self.max_latch() <= expected;
        if refreshes == 0 || late.abs_diff(refreshes * self.period) > tolerance || !early {
            return;
        }
        if self.longer == 0 || displayed > self.last_longer + MISS_MEMORY {
            self.longer = 0;
            self.longer_by = u64::MAX;
        }
        self.last_longer = displayed;
        self.longer += 1;
        self.longer_by = self.longer_by.min(refreshes * self.period);
        if self.longer >= DELAY_EVIDENCE {
            self.set_delay(self.delay + self.longer_by);
        }
    }

    /// Take `delay` as the display's. The misses that showed it raised the
    /// latch requirement for nothing, so that starts over.
    fn set_delay(&mut self, delay: u64) {
        self.longer = 0;
        if delay == self.delay {
            return;
        }
        if self.taken_vblank != 0 {
            self.taken_vblank = (self.taken_vblank + self.delay).saturating_sub(delay);
        }
        self.delay = delay;
        self.latch = 0;
        self.recent_misses = 0;
        self.recent_short = 0;
    }

    /// Judge the frame by when it was shown, and return whether it missed its
    /// vblank taking longer than the deepest lead.
    fn judge(&mut self, frame: &Frame, displayed: u64) -> bool {
        if frame.deadline == 0 || self.period == 0 {
            return false;
        }
        // Only presentation times reported by the display are exact enough to
        // tell the refresh mode by.
        let detect = self.mode == RefreshMode::Unknown && self.every_presentation_reported;
        // A fixed refresh shows frames whole refreshes apart.
        if detect && !self.variable && self.anchor != 0 && displayed > self.anchor {
            let phase = (displayed - self.anchor) % self.period;
            if phase.min(self.period - phase) > self.period / 4 {
                self.suggest(true, displayed);
            }
        }
        // How long after the time asked for the display shows a frame ready by
        // then.
        let ready_in_time = frame.ready != 0 && frame.ready + self.latch <= frame.target;
        if self.variable
            && ready_in_time
            && !frame.missed
            && displayed >= frame.target
            && displayed <= frame.target + self.period / 2
        {
            self.offsets.push(displayed - frame.target);
            let n = self.offsets.size;
            let mut offsets = self.offsets.values;
            let (_, median, _) = offsets[..n].select_nth_unstable(n / 2);
            self.display_offset = *median;
        }

        if !self.variable {
            self.observe_delay(frame, displayed);
        }
        // From here on, the vblank that latched it.
        let displayed = displayed.saturating_sub(self.delay);
        // A frame shown late only because an earlier one took its vblank was
        // displaced, not late itself; one late though ready in time was late
        // for the display's sake.
        let expected = self.expected_vblank(frame);
        self.take(frame.id, displayed);
        if frame.missed || displayed > expected + self.late_after() {
            let lacked_time =
                frame.ready == 0 || frame.ready + self.latch + self.presentation_lead > expected;
            if !frame.missed {
                let short = if lacked_time {
                    0
                } else {
                    (expected - frame.ready).saturating_sub(self.presentation_lead)
                };
                self.count_miss(displayed, short);
            }
            // A variable refresh shows a frame ready in time when asked.
            if detect && self.variable && !lacked_time {
                self.suggest(false, displayed);
            }
            // With a known compositor delay, missing GPU-ready timestamps alone
            // cannot establish that rendering exceeds the throughput budget.
            // Judge the measured CPU work plus pipeline lead; a composition
            // miss is not evidence that a trivial frame needs a lower rate.
            let work = if frame.ready != 0 {
                frame.ready - frame.startable
            } else {
                frame.presented - frame.startable
            };
            return lacked_time
                && ((frame.ready == 0 && self.presentation_lead == 0)
                    || work + self.latch > MAX_LEAD_INTERVALS * self.step());
        }
        if displayed > frame.deadline + self.late_after() {
            return false;
        }
        if displayed >= self.last_decay + self.decay_backoff as u64 * LATCH_DECAY {
            // Give back far more slowly than taken, so a one-off doesn't cost
            // latency for the rest of the session, and less often while that
            // brings misses back.
            if self.decayed {
                self.decay_backoff = 1;
            }
            self.decayed = true;
            self.last_decay = displayed;
            self.latch = (self.latch * 31 / 32).max(self.period / 32);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A simulated display and renderer. CPU work runs from a frame's start to
    /// its present; the GPU runs it after both the present and the previous
    /// frame's GPU work; a fixed display shows it at the first vblank at least
    /// `latch` after ready and after its target (FIFO, one per vblank), a
    /// variable one at max(target, ready + latch, previous + period).
    struct Sim {
        pacer: FramePacer,
        period: u64,
        variable: bool,
        phase: u64,
        latch: u64,
        /// Up to how much more than `latch` a frame needs, varying by frame.
        jitter: u64,
        /// How long after the vblank that latches a frame it's shown.
        delay: u64,
        now: u64,
        id: u64,
        gpu_free: u64,
        last_shown: u64,
        /// (id, ready, shown) queued for feedback, delivered once `now` passes
        /// `shown`.
        pending: Vec<(u64, u64, u64)>,
        shown: Vec<(u64, u64, u64)>, // (id, deadline, shown)
    }

    impl Sim {
        fn new(period: u64, mode: RefreshMode, given: bool) -> Self {
            let mut pacer = FramePacer::new();
            if given {
                pacer.set_refresh_period(period, mode);
            }
            pacer.set_gpu_completion_measured(true);
            Sim {
                pacer,
                period,
                variable: mode == RefreshMode::Variable,
                phase: 1_234_567,
                latch: 500_000,
                jitter: 0,
                delay: 0,
                now: 10 * MS,
                id: 0,
                gpu_free: 0,
                last_shown: 0,
                pending: Vec::new(),
                shown: Vec::new(),
            }
        }

        fn next_vblank_at_or_after(&self, t: u64) -> u64 {
            if t <= self.phase {
                return self.phase;
            }
            self.phase + (t - self.phase).div_ceil(self.period) * self.period
        }

        fn deliver(&mut self) {
            let now = self.now;
            let mut rest = Vec::new();
            for (id, ready, shown) in self.pending.drain(..) {
                if shown <= now {
                    self.pacer.on_frame_ready(id, ready);
                    self.pacer.on_frame_displayed(id, shown);
                } else {
                    rest.push((id, ready, shown));
                }
            }
            self.pending = rest;
        }

        /// Run one frame with the given CPU and GPU costs.
        fn frame(&mut self, cpu: u64, gpu: u64) -> Schedule {
            self.deliver();
            let schedule = self.pacer.schedule(self.now);
            if schedule.deadline != 0 && schedule.start > self.now {
                self.now = schedule.start;
            }
            self.deliver();
            self.id += 1;
            let id = self.id;
            self.pacer.on_frame_started(id, self.now, &schedule);
            self.now += cpu;
            self.pacer.on_frame_presented(id, self.now);
            let ready = self.now.max(self.gpu_free) + gpu;
            self.gpu_free = ready;
            let jitter = if self.jitter != 0 { id.wrapping_mul(0x9e37_79b9_7f4a_7c15) % self.jitter } else { 0 };
            let earliest = (ready + self.latch + jitter).max(self.last_shown + self.period);
            let latched = if self.variable {
                earliest.max(if schedule.deadline != 0 { schedule.target } else { 0 })
            } else {
                let target = if schedule.deadline != 0 { schedule.target - self.period / 2 } else { 0 };
                self.next_vblank_at_or_after(earliest.max(target))
            };
            self.last_shown = latched;
            let shown = latched + self.delay;
            self.pending.push((id, ready, shown));
            self.shown.push((id, schedule.deadline, shown));
            // Unpaced frames run back to back but no more than 3 ahead.
            while self.pending.len() >= 3 {
                self.now = self.now.max(self.pending.iter().map(|p| p.2).min().unwrap());
                self.deliver();
            }
            schedule
        }

        fn run(&mut self, seconds: u64, cpu: u64, gpu: u64) {
            let end = self.now + seconds * 1000 * MS;
            while self.now < end {
                self.frame(cpu, gpu);
            }
        }

        /// Fraction of the last `n` paced frames shown at their deadline.
        fn on_time(&self, n: usize) -> f64 {
            let recent = &self.shown[self.shown.len() - n..];
            let hits = recent
                .iter()
                .filter(|(_, d, s)| *d != 0 && s.abs_diff(*d) <= self.period / 4)
                .count();
            hits as f64 / n as f64
        }
    }

    #[test]
    fn locks_to_vblanks_at_60hz() {
        let period = 16_666_667;
        let mut sim = Sim::new(period, RefreshMode::Fixed, true);
        sim.run(3, 3 * MS, 2 * MS);
        assert_eq!(sim.pacer.step(), period);
        assert!(sim.on_time(100) > 0.97, "on time {}", sim.on_time(100));
        // Deadlines land on vblanks.
        for (_, deadline, _) in &sim.shown[sim.shown.len() - 50..] {
            let off = (deadline - sim.phase) % period;
            assert!(off.min(period - off) < period / 8, "deadline off grid by {off}");
        }
        // The budget covers the 5 ms of work plus the latch but isn't FIFO deep.
        let budget = sim.pacer.budget();
        assert!((5 * MS..10 * MS).contains(&budget), "budget {budget}");
    }

    #[test]
    fn locks_at_165hz_with_estimated_period() {
        let period = 6_060_606;
        let mut sim = Sim::new(period, RefreshMode::Fixed, false);
        sim.run(3, MS, MS);
        assert!(sim.pacer.refresh_period().abs_diff(period) < 20_000, "period {}", sim.pacer.refresh_period());
        assert_eq!(sim.pacer.step(), sim.pacer.refresh_period());
        assert!(sim.on_time(200) > 0.95, "on time {}", sim.on_time(200));
    }

    #[test]
    fn step_rises_when_slow_and_falls_back() {
        let period = 16_666_667;
        let mut sim = Sim::new(period, RefreshMode::Fixed, true);
        sim.run(2, 3 * MS, 2 * MS);
        assert_eq!(sim.pacer.step(), period);
        // 25 ms of GPU work per frame can't keep up with 60 Hz.
        sim.run(3, 3 * MS, 22 * MS);
        assert_eq!(sim.pacer.step(), 2 * period, "step {}", sim.pacer.step());
        assert!(sim.on_time(50) > 0.9, "on time {}", sim.on_time(50));
        // Load drops: the step comes back to one refresh.
        sim.run(6, 3 * MS, 2 * MS);
        assert_eq!(sim.pacer.step(), period);
        let budget = sim.pacer.budget();
        // The budget window still sees the slow frames for 3 s, then forgets.
        assert!(budget < 10 * MS, "budget {budget}");
    }

    /// At 165 Hz, a cold frame whose report gives no time shown, and a ready
    /// time 270 ms after its present (as RADV's queue-operations-end can be).
    /// The next cold frame is scheduled for the next refreshes, not 270 ms out.
    #[test]
    fn unchecked_ready_leaves_cold_budget() {
        let period = 6_060_606;
        let mut sim = Sim::new(period, RefreshMode::Fixed, true);
        sim.run(2, MS, MS);
        let cold = |sim: &mut Sim, ready_after: u64, shown: bool| {
            sim.now += 1000 * MS;
            sim.deliver();
            let available = sim.now;
            let schedule = sim.pacer.schedule_on_demand(sim.now, available);
            sim.now = sim.now.max(schedule.start);
            sim.id += 1;
            sim.pacer.on_frame_started_after(sim.id, sim.now, &schedule, available);
            sim.now += 2 * MS;
            sim.pacer.on_frame_presented(sim.id, sim.now);
            sim.pacer.on_frame_ready(sim.id, sim.now + ready_after);
            let at = sim.next_vblank_at_or_after(schedule.deadline.max(sim.now));
            sim.pacer.on_frame_displayed(sim.id, if shown { at } else { 0 });
            sim.now = sim.now.max(at);
            schedule.deadline - available
        };
        cold(&mut sim, 270 * MS, false);
        let lead = cold(&mut sim, MS, true);
        assert!(lead < 3 * period, "scheduled {} ms out", lead as f64 / 1e6);
    }

    #[test]
    fn budget_tracks_costs() {
        let period = 16_666_667;
        let mut sim = Sim::new(period, RefreshMode::Fixed, true);
        sim.run(4, MS, MS);
        let small = sim.pacer.budget();
        sim.run(4, 6 * MS, 4 * MS);
        let large = sim.pacer.budget();
        assert!(large >= small + 7 * MS, "small {small} large {large}");
        assert_eq!(sim.pacer.step(), period);
        assert!(sim.on_time(100) > 0.95);
    }

    #[test]
    fn variable_refresh_paces_between_vblanks() {
        let period = 6_944_444; // 144 Hz minimum interval
        let mut sim = Sim::new(period, RefreshMode::Variable, true);
        assert!(sim.pacer.is_refresh_variable());
        // 8.5 ms of CPU per frame (GPU work overlaps the next frame's CPU): a
        // fixed display would drop to 72 Hz; VRR settles on a step of whole
        // sixteenths of a refresh just above the cost.
        sim.run(5, 8 * MS + MS / 2, 2 * MS);
        let step = sim.pacer.step();
        assert!(step > 8 * MS + MS / 2 && step <= 10 * MS, "step {step}");
        let recent = &sim.shown[sim.shown.len() - 60..];
        let late = recent.iter().filter(|(_, d, s)| *s > d + period / 4).count();
        assert!(late <= 2, "late {late}");
    }

    #[test]
    fn burst_does_not_lower_rate() {
        let period = 16_666_667;
        let mut sim = Sim::new(period, RefreshMode::Fixed, true);
        sim.run(3, 2 * MS, 2 * MS);
        // One isolated 40 ms hitch.
        sim.frame(40 * MS, 2 * MS);
        sim.run(1, 2 * MS, 2 * MS);
        assert_eq!(sim.pacer.step(), period);
    }

    #[test]
    fn full_rate_behind_a_display_delay() {
        // A display that shows each frame a refresh after the vblank that
        // latched it, however early the frame was ready, and then stops.
        let period = 16_666_667;
        let mut sim = Sim::new(period, RefreshMode::Fixed, true);
        sim.delay = period;
        sim.run(10, 2 * MS, 3 * MS);
        let n = sim.shown.len();
        sim.run(5, 2 * MS, 3 * MS);
        let shown: Vec<u64> = sim.shown[n..].iter().map(|s| s.2).collect();
        let uneven = shown.windows(2).filter(|w| w[1] - w[0] > period + period / 2).count();
        assert_eq!(sim.pacer.step(), period);
        assert!(uneven <= 2, "{uneven} of {} intervals uneven", shown.len());
        assert_eq!(sim.pacer.display_delay(), period);
        assert!(sim.pacer.budget() < 10 * MS, "budget {}", sim.pacer.budget());
        // The delay goes: frames are shown at their vblanks again.
        sim.delay = 0;
        sim.run(3, 2 * MS, 3 * MS);
        assert_eq!(sim.pacer.display_delay(), 0);
        assert!(sim.on_time(100) > 0.95, "on time {}", sim.on_time(100));
    }

    #[test]
    fn full_rate_behind_a_compositor() {
        // A 120 Hz display behind a compositor that takes frames more than a
        // refresh before their vblank, by a varying amount, after a start too
        // costly for the full rate.
        let period = 8_333_333;
        for (need, varies) in [(1.05, 0.0), (1.9, 0.0), (1.3, 0.7)] {
            let mut sim = Sim::new(period, RefreshMode::Fixed, true);
            sim.pacer.set_presentation_lead(period);
            sim.latch = (need * period as f64) as u64;
            sim.jitter = (varies * period as f64) as u64;
            sim.run(2, 9 * MS, MS);
            sim.run(20, 2 * MS, MS);
            assert_eq!(sim.pacer.step(), period, "needing {need}");
            let n = sim.shown.len();
            sim.run(10, 2 * MS, MS);
            let shown: Vec<u64> = sim.shown[n..].iter().map(|s| s.2).collect();
            let uneven = shown.windows(2).filter(|w| w[1] - w[0] > period + period / 2).count();
            assert!(uneven <= 4, "needing {need}: {uneven} of {} intervals uneven", shown.len());
        }
    }
}
