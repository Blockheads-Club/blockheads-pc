//! `com.apportable.cm.MotionManager` (Core Motion on Android). The game steers its rides (boats, carts, the
//! jetpack) by the accelerometer: every world makes a manager and starts accelerometer updates on it. A PC has no
//! such sensor, so the host plays one: [`Vm::accelerate`] hands the game a sample the way Android's sensor listener
//! does. Gyroscope, magnetometer and device motion stay unavailable.

use super::{int, void};
use crate::value::{Obj, Value};
use crate::vm::{Call, JResult, Vm};
use bhpc_cpu::Cpu;

const CLASS: &str = "com/apportable/cm/MotionManager";
/// `MotionManager.ACCELEROMETER`: the stream a sample belongs to.
const ACCELEROMETER: i32 = 1;

fn set_object(c: &mut Call) -> JResult {
    c.vm.set_field(c.this, "mObject", Value::Int(c.int(0)));
    void()
}

pub(super) fn install(vm: &Vm) {
    vm.define(CLASS)
        .field("mObject", "I")
        .method("<init>", "(I)V", set_object)
        .method("setObject", "(I)V", set_object)
        .method("isAccelerometerAvailable", "()I", |_| int(1))
        .method("isGyroAvailable", "()I", |_| int(0))
        .method("isMagnetometerAvailable", "()I", |_| int(0))
        .method("isDeviceMotionAvailable", "()I", |_| int(0))
        .method("startAccelerometerUpdates", "()V", |c| {
            c.vm.st().accelerometer = Some(c.this);
            void()
        })
        .method("stopAccelerometerUpdates", "()V", |c| {
            let mut st = c.vm.st();
            if st.accelerometer == Some(c.this) {
                st.accelerometer = None;
            }
            void()
        })
        .native("acceleration", "(IIFFF)V", false);
}

impl Vm {
    /// The motion manager whose accelerometer updates the game has started.
    pub fn accelerometer(&self) -> Option<Obj> {
        self.st().accelerometer
    }

    /// Hand the game an accelerometer sample (in g, on the axes of iOS) through its `acceleration` native. Nothing
    /// happens while the game has not started accelerometer updates. Call it on the guest main thread.
    pub fn accelerate(&self, cpu: &mut Cpu, x: f32, y: f32, z: f32) -> JResult {
        let Some(manager) = self.accelerometer() else { return void() };
        let handle = self.get_field(manager, "mObject");
        if handle.as_int() == 0 {
            return void();
        }
        let sample = [handle, Value::Int(ACCELEROMETER), Value::Float(x), Value::Float(y), Value::Float(z)];
        self.call_method(cpu, manager, "acceleration", "(IIFFF)V", &sample)
    }
}
