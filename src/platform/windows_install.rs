//! The operation transport and native card factory. The caller supplies only an
//! intent; the retained device is established by fresh OS checks in the helper.
use super::{
    windows_control::Endpoint,
    windows_media::{Choice, Lease},
};
use crate::native_stream::{self, Channel};
use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::sync::{Arc, atomic::AtomicBool};

impl Channel for Endpoint {
    fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        Endpoint::send(self, message)
    }
    fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        Endpoint::receive(self)
    }
    fn reader(&self, stop: Arc<AtomicBool>) -> Result<Self> {
        self.operation_reader(stop)
    }
    fn await_controller_close(&self) -> Result<()> {
        self.await_controller_close()
    }
}

pub fn serve(nonce: &str, controller_pid: u32, controller_created: u64) -> Result<()> {
    ensure!(
        super::windows_helper_entry::is_elevated()?,
        "native installation requires the elevated helper"
    );
    let channel = Endpoint::connect_operation(nonce, controller_pid, controller_created)?;
    native_stream::serve(
        channel,
        |choice: &Choice, minimum, large_ack, unmount, cancel| {
            Lease::prepare(choice, minimum, large_ack, unmount, cancel)
        },
    )
}
