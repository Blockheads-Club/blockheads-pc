//! `com.apportable.cm.MotionManager`: the accelerometer the host plays.

use crate::tests::Env;
use crate::*;
use std::sync::{Arc, Mutex};

const CLASS: &str = "com/apportable/cm/MotionManager";

type Samples = Arc<Mutex<Vec<(i32, i32, [f32; 3])>>>;

/// An environment whose `acceleration` native records its arguments.
fn recording() -> (Env, Samples) {
    let e = Env::new();
    let samples = Samples::default();
    let s = samples.clone();
    e.vm.define(CLASS).method("acceleration", "(IIFFF)V", move |c| {
        s.lock().unwrap().push((c.int(0), c.int(1), [c.float(2), c.float(3), c.float(4)]));
        Ok(Value::Void)
    });
    (e, samples)
}

#[test]
fn only_the_accelerometer_is_available() {
    let mut e = Env::new();
    let m = e.new_obj(CLASS, "(I)V", &[Value::Int(0x1234)]);
    assert_eq!(e.vm.get_field(m, "mObject").as_int(), 0x1234);
    let mut answer = |name: &str| e.call(m, name, "()I", &[]).unwrap().as_int();
    assert_eq!(answer("isAccelerometerAvailable"), 1);
    assert_eq!(answer("isGyroAvailable"), 0);
    assert_eq!(answer("isMagnetometerAvailable"), 0);
    assert_eq!(answer("isDeviceMotionAvailable"), 0);
}

#[test]
fn samples_reach_the_manager_that_started_updates() {
    let (mut e, samples) = recording();
    let (a, b) = (e.new_obj(CLASS, "(I)V", &[Value::Int(7)]), e.new_obj(CLASS, "(I)V", &[Value::Int(8)]));
    e.vm.accelerate(&mut e.cpu, 1.0, 2.0, 3.0).unwrap();
    assert!(samples.lock().unwrap().is_empty(), "no updates were started");
    e.call(a, "startAccelerometerUpdates", "()V", &[]).unwrap();
    assert_eq!(e.vm.accelerometer(), Some(a));
    e.vm.accelerate(&mut e.cpu, -0.7, 0.25, -0.7).unwrap();
    assert_eq!(samples.lock().unwrap()[..], [(7, 1, [-0.7, 0.25, -0.7])], "the ObjC object, ACCELEROMETER, x y z");
    // Another manager that stops does not stop this one.
    e.call(b, "stopAccelerometerUpdates", "()V", &[]).unwrap();
    assert_eq!(e.vm.accelerometer(), Some(a));
    // A manager that lost its ObjC object gets nothing.
    e.call(a, "setObject", "(I)V", &[Value::Int(0)]).unwrap();
    e.vm.accelerate(&mut e.cpu, 0.0, 0.0, -1.0).unwrap();
    assert_eq!(samples.lock().unwrap().len(), 1);
    e.call(a, "stopAccelerometerUpdates", "()V", &[]).unwrap();
    assert_eq!(e.vm.accelerometer(), None);
}
