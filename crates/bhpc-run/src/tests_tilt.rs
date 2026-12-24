//! The accelerometer feed: the reading goes to the game's native on the main thread, at a sensor's pace.

use crate::tilt::{TiltFeed, SAMPLE_MS};
use bhpc_input::{Acceleration, Tilt};
use bhpc_jni::{Value, VmConfig};
use std::sync::{Arc, Mutex};

const CLASS: &str = "com/apportable/cm/MotionManager";

fn rig() -> (Box<bhpc_cpu::Cpu>, bhpc_jni::Jni) {
    let (cpu, st) = crate::new_env(Box::new(std::io::sink()), None).unwrap();
    let cfg = VmConfig::new(bhpc_jni::Platform::default(), Box::new(bhpc_jni::MemAssets::default()));
    let jni = bhpc_jni::install(&cpu, cpu.mem().clone(), Box::new(crate::apkrun::BionicHeap(st)), cfg).unwrap();
    (cpu, jni)
}

#[test]
fn the_game_gets_the_reading_at_a_sensors_pace() {
    let (mut cpu, jni) = rig();
    let vm = jni.vm.clone();
    let samples = Arc::new(Mutex::new(Vec::<[f32; 3]>::new()));
    let s = samples.clone();
    vm.define(CLASS).method("acceleration", "(IIFFF)V", move |c| {
        s.lock().unwrap().push([c.float(2), c.float(3), c.float(4)]);
        Ok(Value::Void)
    });
    let manager = vm.new_object(&mut cpu, CLASS, "(I)V", &[Value::Int(5)]).unwrap();
    vm.call_method(&mut cpu, manager, "startAccelerometerUpdates", "()V", &[]).unwrap();
    let feed = TiltFeed::default();
    let rest = Tilt::default().acceleration((0.0, 0.0));
    assert_eq!(feed.reading(), rest, "a device nobody leans");
    feed.frame(&vm, &mut cpu, SAMPLE_MS - 1).unwrap();
    assert!(samples.lock().unwrap().is_empty(), "too early for the first sample");
    feed.frame(&vm, &mut cpu, 1000).unwrap();
    feed.set(Acceleration { x: 0.5, y: 0.25, z: -1.0 });
    feed.frame(&vm, &mut cpu, 1000 + SAMPLE_MS - 1).unwrap();
    feed.frame(&vm, &mut cpu, 1000 + SAMPLE_MS).unwrap();
    assert_eq!(samples.lock().unwrap()[..], [[rest.x, rest.y, rest.z], [0.5, 0.25, -1.0]]);
}

#[test]
fn a_failing_native_turns_the_feed_off() {
    let (mut cpu, jni) = rig();
    let vm = jni.vm.clone();
    let calls = Arc::new(Mutex::new(0));
    let n = calls.clone();
    vm.define(CLASS).method("acceleration", "(IIFFF)V", move |_| {
        *n.lock().unwrap() += 1;
        Err(bhpc_jni::Throw::Stop(bhpc_cpu::Stop::Host("boom".into())))
    });
    let manager = vm.new_object(&mut cpu, CLASS, "(I)V", &[Value::Int(5)]).unwrap();
    vm.call_method(&mut cpu, manager, "startAccelerometerUpdates", "()V", &[]).unwrap();
    let feed = TiltFeed::default();
    let e = feed.frame(&vm, &mut cpu, 1000).unwrap_err();
    assert!(e.contains("MotionManager.acceleration") && e.contains("boom"), "{e}");
    feed.frame(&vm, &mut cpu, 5000).unwrap();
    assert_eq!(*calls.lock().unwrap(), 1, "it is not called again");
}
