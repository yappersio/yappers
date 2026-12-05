//! The system's own word that its audio devices changed: one added, removed, enabled or
//! disabled, or a new system default. A call whose devices do not open tries them again at
//! once on it instead of waiting out its retry pause.
//!
//! Windows tells it through `IMMNotificationClient` on a thread of the system's. Elsewhere this
//! module watches nothing: the app's web view reports a device change (`devicechange`) there.

/// A running watch; dropping it stops it, without waiting.
pub struct AudioDeviceWatch {
    #[cfg(target_os = "windows")]
    _watch: windows_watch::Watch,
}

impl AudioDeviceWatch {
    /// Calls `on_change` at every device change until the watch drops. `on_change` runs on the
    /// system's notification thread and must not block. `None` where this platform has no
    /// watch here, or the system refused one.
    #[must_use]
    pub fn start(on_change: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            windows_watch::Watch::start(std::sync::Arc::new(on_change))
                .map(|watch| Self { _watch: watch })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = on_change;
            None
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_watch {
    use std::{
        sync::{Arc, mpsc},
        thread,
    };

    use windows::Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
            IMMNotificationClient_Impl, MMDeviceEnumerator, eConsole,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    };
    use windows_core::PCWSTR;

    type OnChange = Arc<dyn Fn() + Send + Sync>;

    /// The watch's own thread holds the registration in the multithreaded apartment until the
    /// watch drops.
    pub(super) struct Watch {
        stop: mpsc::Sender<()>,
    }

    impl Watch {
        pub(super) fn start(on_change: OnChange) -> Option<Self> {
            let (stop, stopped) = mpsc::channel::<()>();
            let (ready, readied) = mpsc::sync_channel::<bool>(1);
            thread::Builder::new()
                .name("hub-audio-device-watch".to_owned())
                .spawn(move || {
                    // SAFETY: this thread's own apartment, left below on every path.
                    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
                        let _ = ready.send(false);
                        return;
                    }
                    match register(on_change) {
                        Some((enumerator, client)) => {
                            let _ = ready.send(true);
                            // Until the watch drops (or its owner is gone).
                            let _ = stopped.recv();
                            // SAFETY: the client registered on this enumerator above. The call
                            // waits for a callback in progress, which never blocks.
                            let _ = unsafe {
                                enumerator.UnregisterEndpointNotificationCallback(&client)
                            };
                            drop(client);
                            drop(enumerator);
                        }
                        None => {
                            let _ = ready.send(false);
                        }
                    }
                    // SAFETY: balances the successful `CoInitializeEx` above.
                    unsafe { CoUninitialize() };
                })
                .ok()?;
            readied.recv().unwrap_or(false).then_some(Self { stop })
        }
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            // The thread unregisters and leaves; nothing here waits for it.
            let _ = self.stop.send(());
        }
    }

    /// Registers a notification client calling `on_change`; must run in the multithreaded
    /// apartment.
    fn register(on_change: OnChange) -> Option<(IMMDeviceEnumerator, IMMNotificationClient)> {
        // SAFETY: called in the multithreaded apartment this thread entered.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?;
        let client: IMMNotificationClient = Notifier { on_change }.into();
        // SAFETY: `client` is a live COM object the enumerator takes a reference to.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }.ok()?;
        Some((enumerator, client))
    }

    /// The notification client: every device change but a property's calls `on_change`.
    #[windows_core::implement(IMMNotificationClient)]
    struct Notifier {
        on_change: OnChange,
    }

    impl IMMNotificationClient_Impl for Notifier_Impl {
        fn OnDeviceStateChanged(
            &self,
            _device: &PCWSTR,
            _state: DEVICE_STATE,
        ) -> windows_core::Result<()> {
            (self.on_change)();
            Ok(())
        }

        fn OnDeviceAdded(&self, _device: &PCWSTR) -> windows_core::Result<()> {
            (self.on_change)();
            Ok(())
        }

        fn OnDeviceRemoved(&self, _device: &PCWSTR) -> windows_core::Result<()> {
            (self.on_change)();
            Ok(())
        }

        fn OnDefaultDeviceChanged(
            &self,
            _flow: EDataFlow,
            role: ERole,
            _device: &PCWSTR,
        ) -> windows_core::Result<()> {
            // Each default changes once per role; the console role is the one opened.
            if role == eConsole {
                (self.on_change)();
            }
            Ok(())
        }

        fn OnPropertyValueChanged(
            &self,
            _device: &PCWSTR,
            _key: &PROPERTYKEY,
        ) -> windows_core::Result<()> {
            Ok(())
        }
    }
}
