/* SPDX-License-Identifier: MIT */
/* V1-8 MO-1b: the camera-path evaluator of the Director (SECMO-8, -9, -10).
 * FORMAT.md "Camera path evaluation" is normative; crates/lbench-pack/src/
 * path.rs (path::eval) is the reference, same f32 operations in the same
 * order. + - * / only: no math library header, no square root (the compiler precomputes
 * the centripetal knots). Every divisor is guarded (<= 0 or not finite is an
 * error, never a NaN pose). No allocation. */
#ifndef LB_MOTION_H
#define LB_MOTION_H

#include <stdint.h>
#include "plan.h"

/* One path key as the plan carries it (decoded cells): time (ms since motion
 * start), position (m), rotation (radians; x pitch, y roll, z unwrapped yaw),
 * FOV (degrees), centripetal knot (0 for linear paths). */
typedef struct {
    uint32_t t_ms;
    float pos[3];
    float rot[3];
    float fov;
    float knot;
} lb_key;

/* One scene's camera path. coord_flag is key 0's cam_coord bool cell;
 * rot_order and rot_flag key 0's cam_rot i32 and bool cells (the cells the
 * evaluator does not interpolate; every key carries the same values). */
typedef struct {
    uint8_t interp;
    uint8_t focus;
    uint16_t n;
    uint64_t coord_flag;
    uint64_t rot_order;
    uint64_t rot_flag;
    lb_key keys[LB_PATH_MAX_KEYS];
} lb_path;

/* One evaluated pose. rot[2] is wrapped into (-pi, pi]; exhausted is set at
 * or after the last key's time (the last pose is held, SECMO-10). */
typedef struct {
    float pos[3];
    float rot[3];
    float fov;
    int exhausted;
} lb_pose;

/* Evaluation results (reference path::EvalErr). */
enum { LB_EVAL_OK = 0, LB_EVAL_SHAPE, LB_EVAL_DIVISOR, LB_EVAL_NONFINITE, LB_EVAL_WRAP };

/* The f32 bits of pi and 2 pi; the most wrap steps. */
#define LB_PI_BITS 0x40490fdbu
#define LB_TWO_PI_BITS 0x40c90fdbu
#define LB_WRAP_STEPS_MAX 8

/* Scene `scene`'s path from a decoded plan: 1 loaded, 0 the scene has no
 * path header, -1 malformed (never for a plan lb_plan_decode accepted). */
int lb_path_load(const lb_plan *p, uint16_t scene, lb_path *out);
/* The pose at t_us microseconds since motion start; LB_EVAL_OK or an error. */
int lb_path_eval(const lb_path *p, uint64_t t_us, lb_pose *out);
/* Wrap a yaw into (-pi, pi] (reference path::wrap_yaw). */
int lb_wrap_yaw(float z, float *out);
/* 1 when the f32 is finite (exponent not all ones). */
int lb_f32_finite(float x);

#endif
