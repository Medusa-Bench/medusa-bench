/* SPDX-License-Identifier: MIT */
/* The Director core (V1-4 s2-s5, SECV14-1..-14). Backend-independent: it
 * sees only lb_hook_v1 and lb_os. lb_director_step() is called once per
 * script-fiber tick and never blocks. */
#ifndef LB_DIRECTOR_H
#define LB_DIRECTOR_H

#include <stdint.h>
#include "lb_hook_v1.h"
#include "lb_os.h"

/* Director-internal fixed timings (BUILD-DECISION: lbench-plan/2 carries no
 * scene durations; V1-4 holds each scene for a fixed settle and window). */
#define LB_SETTLE_MS 60000u
#define LB_WINDOW_MS 60000u
/* V1-5b.VS (SECVS-7): the load sequence. PRESTREAM requests collision at the
 * target for LB_PRESTREAM_MS before the teleport; ARRIVE then needs the player
 * within LB_ARRIVE_RADIUS_M of the target and collision loaded around it on
 * LB_ARRIVE_HOLD consecutive 1 Hz polls, else after LB_ARRIVE_CAP_MS the scene
 * is skipped (SKIP <s> ANCHOR_UNREACHED). */
#define LB_PRESTREAM_MS 2000u
#define LB_ARRIVE_CAP_MS 120000u
#define LB_ARRIVE_RADIUS_M 2.0f
#define LB_ARRIVE_HOLD 3u
/* V1-5b.VS (SECVS-3): before the first GATE the Director waits for the host's
 * go event (Local\lbench-go-<nonce>) at most this long after ARMED (TIMEOUT). */
#define LB_GO_TIMEOUT_MS 900000u
#define LB_POLL_MS 1000u
/* FIX-8: a step gap over LB_GAP_MS is a stall worth logging (STALL); only a
 * gap over LB_LOST_MS (outside a measure window) or LB_LOST_WINDOW_MS (in
 * PH_MEASURE) means the script thread is lost (GAP + THREAD_LOST). */
#define LB_GAP_MS 2000u
#define LB_LOST_MS 600000u
#define LB_LOST_WINDOW_MS 10000u
#define LB_HEARTBEAT_MS 10000u
/* 0.1.1 (COUNTER_DISAGREE): the game timer (GET_GAME_TIMER) advances by at
 * most about 1/15 s per frame however long the frame took, so a window with
 * long frames falls behind the PC clock by their excess (stored runs: 59-68 ms
 * apparent cap per single long frame; six ~435 ms frames = -2210 ms). The
 * Director reads QPC once per script-fiber step, never the game timer per
 * step, so a window's clamp_ms (WINDOW line) is
 *   sum over the window's step gaps g (QPC us, each from the later of the
 *   previous step and MEASURE_OPEN) of max(0, g - LB_FRAME_CAP_US), / 1000.
 * A gap at or under the cap adds nothing. When every step is one frame
 * (MOTION/DENSITY ticks == frames) this is the time the game timer could not
 * count; when a step spans several frames it is only an upper bound (the
 * analyzer then ignores it). LB_FRAME_CAP_US is 1/15 s rounded up, so the
 * value never exceeds the frames' real excess. The sum saturates at
 * LB_CLAMP_MAX_MS. */
#define LB_FRAME_CAP_US 66667u
#define LB_CLAMP_MAX_MS 600000u
#define LB_HOOK_VERSION_PIN 0x000600u
/* V1-8 MO-1b (SECMO-7): a scene with a camera path waits after CAMERA until
 * IS_CAM_RENDERING(camera) is true (low 32 bits == 1) on LB_READY_HOLD
 * consecutive 1 Hz polls; after LB_READY_CAP_MS it is skipped
 * (SKIP <s> CAMERA_NOT_RENDERING). */
#define LB_READY_HOLD 3u
#define LB_READY_CAP_MS 10000u
/* V1-8 MO-1b (M2): the focus velocity is the path's look-ahead difference,
 * (pos(t + LB_FOCUS_AHEAD_MS) - pos(t)) * LB_FOCUS_VEL_SCALE (m/s). */
#define LB_FOCUS_AHEAD_MS 500u
#define LB_FOCUS_VEL_SCALE 2.0f
/* V1-8 MO-1b: the 1 Hz deviation readback in a window is off-path when the
 * rendered camera is farther than max(LB_DEV_MIN_M, speed x LB_DEV_LAG_S)
 * from the last pushed position; MOTION dev_max_dm is capped at LB_DEV_CAP_DM. */
#define LB_DEV_MIN_M 2.0f
#define LB_DEV_LAG_S 0.25f
#define LB_DEV_CAP_DM 10000u
/* MO-3 (SECMO3-12): the clock readback (GET_CLOCK_HOURS, GET_CLOCK_MINUTES)
 * matches when the game clock is at most elapsed / LB_CLOCK_FAST_MS_PER_MIN +
 * LB_CLOCK_SLACK_MIN minutes ahead of the last SET_CLOCK_TIME (mod 24 h), or
 * at most LB_CLOCK_SLACK_MIN behind. 2000 ms per game minute is the fastest
 * rate on record (R19 A.4 names 5000); the bound is a tolerance, not a rate. */
#define LB_CLOCK_FAST_MS_PER_MIN 2000u
#define LB_CLOCK_SLACK_MIN 2u

/* R21 S4a (SECDR-6): the seat waits at least LB_SEAT_AGE_MS after the spawn
 * returned (host checks at each 1 Hz poll), then one SET_PED_INTO_VEHICLE and
 * at most LB_SEAT_STEPS steps for IS_PED_IN_VEHICLE == 1 (else SKIP <s>
 * SEAT_FAILED). SECDR-3/-13, R23 find 1: the teardown's unseat waits at most
 * LB_UNSEAT_STEPS steps for LB_FOOT_HOLD consecutive positive "out" polls
 * (DOES_ENTITY_EXIST(vehicle) == 1 as the fault guard, IS_PED_IN_ANY_VEHICLE
 * == 0 and the driver seat not the player); while not out, the forced-out
 * fallback (VISE trainer.cpp:6195-6205, MIT) every LB_UNSEAT_FALLBACK_EVERY
 * steps up to step LB_UNSEAT_FALLBACK_LAST, never on a step whose player
 * changed; unseat plus delete waits stay within 150 steps. The fallback puts
 * the player LB_UNSEAT_SIDE_M to the vehicle's left (the driver side) and
 * LB_UNSEAT_DZ_M up. */
#define LB_SEAT_AGE_MS 2000u
#define LB_SEAT_STEPS 60u
#define LB_UNSEAT_STEPS 60u
#define LB_UNSEAT_FALLBACK_EVERY 2u
#define LB_UNSEAT_FALLBACK_LAST 12u
#define LB_UNSEAT_SIDE_M 2.5f
#define LB_UNSEAT_DZ_M 0.05f
#define LB_FOOT_HOLD 2u
/* D6 (run-6 review): the teardown's unseat starts with the normal exit
 * (TASK_LEAVE_ANY_VEHICLE) and waits up to LB_LEAVE_WAIT_MS (and at most
 * LB_LEAVE_STEPS steps, for a stuck clock) for the same out confirm; only then
 * CLEAR_PED_TASKS_IMMEDIATELY and the forced-out fallback as above. */
#define LB_LEAVE_WAIT_MS 3000u
#define LB_LEAVE_STEPS 1500u
/* F7 (recording review: seated vehicles airborne at spawn): once the seat is
 * confirmed, SET_VEHICLE_ON_GROUND_PROPERLY(vehicle, 0, 0, 0) is issued once
 * (veh_ground, in every seat call set), then the camera and the window wait
 * until the vehicle's z speed, from GET_ENTITY_COORDS samples at least
 * LB_VSETTLE_SAMPLE_MS apart, stays under LB_VSETTLE_VZ m/s for
 * LB_VSETTLE_HOLD_MS; at most LB_VSETTLE_MAX_MS from the confirm (then the
 * scene goes on as before). A faulted or zero pose restarts the hold. The
 * host checks run at 1 Hz while it waits. */
#define LB_VSETTLE_VZ 0.2f
#define LB_VSETTLE_HOLD_MS 500u
#define LB_VSETTLE_MAX_MS 3000u
#define LB_VSETTLE_SAMPLE_MS 100u
/* OL1 (ONE LAUNCH): the scene after a seated-vehicle scene that is not the
 * plan's last (a drive before combat) starts with SCENE <s> RESET. The reset
 * itself is the seated scene's own teardown (stop, unseat, vehicle delete,
 * wanted, density and world restores, invincibility undone; a leftover or a
 * failed unseat still ends the launch); the scene then pins its own clock and
 * weather and, before its window opens, waits until the player's z speed
 * (GET_ENTITY_COORDS samples at least LB_VSETTLE_SAMPLE_MS apart) stays
 * under LB_VSETTLE_VZ m/s for LB_RESET_HOLD_MS, at most LB_RESET_MAX_MS from
 * SETTLE start (then the window opens as before). Per-plan budgets are never
 * reset. OL2: the same after each of up to LB_PLAN_MAX_SEATS seated scenes
 * (several drives in one launch); a scene that is itself seated (the next
 * drive) also starts with RESET; its z wait is bounded the same way (for a
 * scene whose settle_min is at least LB_RESET_MAX_MS, as in every shipped
 * drive and combat pack, it cannot move the window). */
#define LB_RESET_HOLD_MS 1000u
#define LB_RESET_MAX_MS 10000u
/* R20 S2 / R21 (SECST-7, SECDR-11): the DRIVE <s> <u> bits (the analyzer's
 * DRIVE_CODES, low bit first). */
#define LB_DRIVE_DEATH 1u
#define LB_DRIVE_STUCK 2u
#define LB_DRIVE_ROUTE 4u
#define LB_DRIVE_SEAT 8u
#define LB_DRIVE_WANTED 16u
#define LB_DRIVE_VEHICLE 32u
/* R21 S4b/S5 (SECDR-7, -8; SECST-4, -5, -7): the closed-loop drive. A write
 * batch (vehicle heading when needed, then forward speed) at most every
 * LB_DRIVE_WRITE_MS, each after the positive checks; no catch-up after a
 * stall. The target is the active candidate's next route point, reached
 * within LB_DRIVE_REACH_M; the heading changes at most LB_DRIVE_TURN_RAD per
 * write; nothing vertical is written (H1). A pose that is
 * zero, not finite or over LB_DRIVE_JUMP_M from the last one is a forced move
 * (or a fault): writes end. Stuck: under LB_DRIVE_STUCK_M of progress per
 * LB_DRIVE_STUCK_MS on LB_DRIVE_STUCK_BLOCK checks in a row; deviation: over
 * LB_DRIVE_DEV_M from the route segment for LB_DRIVE_DEV_BLOCK_MS. A route
 * whose last point is within LB_DRIVE_LOOP_M of its first is a loop. */
#define LB_DRIVE_WRITE_MS 200u
#define LB_DRIVE_REACH_M 8.0f
#define LB_DRIVE_TURN_RAD 0.15f
/* H1 (the "twerk" fix): the drive is a forward speed along the vehicle's own
 * heading (SET_VEHICLE_FORWARD_SPEED, never a velocity with a vertical part,
 * so the suspension is never pushed) plus a gentle heading: the aim point
 * blends from the target toward the next route point from LB_DRIVE_LOOK_M
 * down to LB_DRIVE_REACH_M (continuous at the advance), the wanted bearing is
 * low-passed (LB_DRIVE_AIM_LP per batch), the heading follows it with gain
 * LB_DRIVE_TURN_GAIN capped at LB_DRIVE_TURN_RAD per write, and a heading
 * write happens only when the step exceeds LB_DRIVE_HD_DEAD_RAD or every
 * LB_DRIVE_HD_REFRESH batches (straights: no heading writes fighting the
 * physics). The speed slews by at most LB_DRIVE_ACCEL up / LB_DRIVE_DECEL down
 * per batch from 0 at the drive start, and slows in turns (down to
 * LB_DRIVE_TURN_SLOW of the route speed at a 1 rad heading error), never
 * under LB_DRIVE_SPD_MIN once moving. */
#define LB_DRIVE_LOOK_M 25.0f
#define LB_DRIVE_AIM_LP 0.5f
#define LB_DRIVE_TURN_GAIN 0.5f
#define LB_DRIVE_HD_DEAD_RAD 0.01f
/* D6 (run-6 review: the uphill twerk): a batch move of at least
 * LB_DRIVE_SLOPE_MIN_M horizontally with |dz| / dxy over LB_DRIVE_SLOPE_GRADE
 * (about 3 degrees) holds the on-a-grade mode for LB_DRIVE_SLOPE_HOLD batches:
 * the heading is written only when the step exceeds LB_DRIVE_SLOPE_TURN_RAD and
 * at least LB_DRIVE_SLOPE_HD_EVERY batches after the last write (no 1 Hz
 * refresh), and the target speed is scaled by LB_DRIVE_SLOPE_SLOW. */
#define LB_DRIVE_SLOPE_MIN_M 0.5f
#define LB_DRIVE_SLOPE_GRADE 0.05f
#define LB_DRIVE_SLOPE_HOLD 5u
#define LB_DRIVE_SLOPE_TURN_RAD 0.08f
#define LB_DRIVE_SLOPE_HD_EVERY 4u
#define LB_DRIVE_SLOPE_SLOW 0.75f
#define LB_DRIVE_HD_REFRESH 5u
#define LB_DRIVE_ACCEL 1.0f
#define LB_DRIVE_DECEL 2.0f
#define LB_DRIVE_TURN_SLOW 0.4f
#define LB_DRIVE_SPD_MIN 1.0f
#define LB_DRIVE_XY_MAX 20.0f
#define LB_DRIVE_JUMP_M 50.0f
#define LB_DRIVE_STUCK_MS 5000u
#define LB_DRIVE_STUCK_M 2.0f
#define LB_DRIVE_STUCK_BLOCK 2u
#define LB_DRIVE_DEV_M 30.0f
#define LB_DRIVE_DEV_BLOCK_MS 10000u
#define LB_DRIVE_LOOP_M 30.0f
/* SECDR-7: the teardown stop: forward speed 0, the vehicle frozen, then a
 * pose poll every LB_STOP_POLL_STEPS steps until two polls in a row are within
 * LB_STOP_STILL_M (at most LB_STOP_STEPS steps; with the unseat and delete
 * waits about 160 steps in all, SECDR-13). */
#define LB_STOP_STEPS 40u
#define LB_STOP_POLL_STEPS 8u
#define LB_STOP_STILL_M 0.2f
/* R21 player guard: at each window open and every 1 Hz readback of a window
 * (scenes whose call set has the guard natives, i.e. with a teleport), the
 * player is dead (IS_ENTITY_DEAD == 1 or a changed PLAYER_PED_ID), has health
 * <= 0, is in water (IS_ENTITY_IN_WATER == 1), or fell: z more than
 * LB_GUARD_FALL_M below the window-open z (on foot) or below the previous
 * 1 Hz sample (seated: roads climb and fall; a combat scene too: blast
 * knockback and ragdoll on elevated roads, run 4). Any of them excludes the window
 * (one PLAYER <s> <u> line after WINDOW; the analyzer's PLAYER_CODES). */
#define LB_GUARD_FALL_M 20.0f
#define LB_PLAYER_DEAD 1u
#define LB_PLAYER_HEALTH0 2u
#define LB_PLAYER_WATER 4u
#define LB_PLAYER_FALL 8u
/* R21 S7 (close explosions): an explosion record is issued only while the
 * player's live position is at least LB_FX_PLAYER_MIN_M from its point (the
 * compiler keeps every point >= 30 m from the carrier anchor; the arrival
 * check allows 2 m; Kerosene's own skip rule is 3 m x sqrt(size) at size 1);
 * closer, zero or not finite: no explosion, the run stops (FX_NEAR). */
#define LB_FX_PLAYER_MIN_M 25.0f
/* R23 combat: in an fx scene with no scripted camera (the compiler allows that
 * only for a combat block: points 8..25 m from the carrier, the player
 * invincible) the least live player distance is this (8 m minus the 2 m
 * arrival tolerance). */
#define LB_FX_COMBAT_PLAYER_MIN_M 6.0f
/* G1: a bullet of the combat scene is fired only while the live player is at
 * least this far from its whole line (the compiler keeps 3 m from the walk and
 * 4 m from every target); closer, zero or not finite: the shot is skipped. */
#define LB_SHOT_PLAYER_MIN_M 3.0f
/* R26 S8: the crowd readback of a scene with a crowd carrier record (only the
 * v01, vs-drive and vs-combat probe steps compile one). At each 1 Hz readback
 * of its window a sample is due: on the next step the peds (type 1) within
 * LB_CROWD_RADIUS_M of the player's live position are counted, on the step
 * after that the vehicles (type 2), so no step pays for both. One count is
 * one game item set created, filled, sized and destroyed in that step: only
 * int cells cross the boundary (no Director buffer, no game pointer read).
 * A changed player, a position outside the world domain, a set handle <= 0,
 * a size outside 0..LB_CROWD_MAX drops the sample (counted as bad). At most
 * LB_CROWD_SAMPLES samples per window; one CROWD <s> peds=min/med/max
 * vehicles=min/med/max samples=n bad=k line after WINDOW (the lower median;
 * all zero with samples=0). The counts include the player ped and, in a
 * seated scene, the player's own vehicle. */
#define LB_CROWD_RADIUS_M 50.0f
#define LB_CROWD_TYPE_PEDS 1
#define LB_CROWD_TYPE_VEHICLES 2
#define LB_CROWD_MAX 1024
#define LB_CROWD_SAMPLES 512u
/* R21 S4b/S6: the ROUTE <s> <k> <code> codes (the analyzer's ROUTE_CODES). */
#define LB_ROUTE_OK 0u
#define LB_ROUTE_STUCK 1u
#define LB_ROUTE_JUMP 2u
#define LB_ROUTE_WANTED 3u
#define LB_ROUTE_DEVIATION 4u
#define LB_ROUTE_LOST 5u
#define LB_ROUTE_UNFINISHED 6u
#define LB_ROUTE_UNTRIED 7u

enum { LB_ST_INIT = 0, LB_ST_IDLE, LB_ST_DORMANT, LB_ST_RUN, LB_ST_DONE };

/* Bind the tables (DllMain-free: the backend calls this from the first
 * fiber step; tests call it directly). */
void lb_director_bind(const lb_hook_v1 *hook, const lb_os *os);
/* One non-blocking step. */
void lb_director_step(void);
/* Test support: state, native-call count, last refusal code. */
int lb_director_state(void);
uint64_t lb_director_native_calls(void);
int lb_director_last_code(void);
/* Test support: forget the module state (a new module instance). */
void lb_director_reset(void);
#ifdef LB_DIRECTOR_TESTS
/* Test support (director/tests builds only). */
void *lb_director_test_path_ptr(void);
void lb_director_test_forget_camera(void);
/* OL2: set the count of seat records issued since arming. */
void lb_director_test_set_seats(uint32_t n);
int lb_director_test_call(uint32_t dni);
/* MO-4 (SECMO4-7): 1 iff any pre-window phase filter admits plan native `index`. */
int lb_director_test_phase_admits(uint16_t index);
/* 0.1.1: one clamp_add on the given open-window state; the new clamp_us. */
uint64_t lb_director_test_clamp(uint64_t win_open_us, uint64_t clamp_us, uint64_t prev_us, uint64_t now);
#endif

#endif
