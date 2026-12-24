//! MTA listener for the opt-in activity island. The initial read and every
//! reconnect establish a baseline. No message is fetched while access is absent.
use super::{
    bluetooth::with_com,
    notifications::{Note, note},
};
use std::{
    collections::HashMap,
    sync::mpsc::{SyncSender, sync_channel},
    time::Duration,
};
use windows::{
    Foundation::TypedEventHandler,
    UI::Notifications::{
        Management::{
            UserNotificationListener as Listener, UserNotificationListenerAccessStatus as Access,
        },
        NotificationKinds, ToastNotificationManager, ToastNotificationMode,
        UserNotificationChangedEventArgs,
    },
};

#[derive(Default, Debug)]
pub struct Changes {
    pub added: Vec<Note>,
    pub removed: Vec<u32>,
    pub quiet: bool,
    pub baseline: bool,
}

struct Events(Listener, Option<i64>);
impl Drop for Events {
    fn drop(&mut self) {
        if let Some(t) = self.1 {
            let _ = self.0.RemoveNotificationChanged(t);
        }
    }
}

pub fn listen(tx: SyncSender<Changes>) -> Result<(), String> {
    with_com(|| {
        let l = Listener::Current()?;
        if l.GetAccessStatus()? != Access::Allowed {
            return Ok(());
        }
        let (wake, rx) = sync_channel(1);
        let handler =
            TypedEventHandler::<Listener, UserNotificationChangedEventArgs>::new(move |_, _| {
                let _ = wake.try_send(());
                Ok(())
            });
        // Some unpackaged Windows builds allow snapshots but refuse event registration.
        let events = Events(l.clone(), l.NotificationChanged(&handler).ok());
        let manager = ToastNotificationManager::GetDefault()?;
        let mut last: Option<HashMap<u32, i64>> = None;
        loop {
            if l.GetAccessStatus()? != Access::Allowed {
                return Ok(());
            }
            let mut now = HashMap::new();
            let mut packet = Changes {
                quiet: manager.NotificationMode()? != ToastNotificationMode::Unrestricted,
                baseline: last.is_none(),
                ..Default::default()
            };
            let items = l.GetNotificationsAsync(NotificationKinds::Toast)?.join()?;
            for n in items {
                let id = n.Id()?;
                let stamp = n.CreationTime()?.UniversalTime;
                now.insert(id, stamp);
                if let Some(prev) = &last {
                    if !packet.quiet && prev.get(&id) != Some(&stamp) {
                        let mut item = note(&n)?;
                        // Bound the text passed between threads. No URLs, images or markup from a toast.
                        for s in [&mut item.title, &mut item.body, &mut item.app] {
                            *s = s
                                .chars()
                                .filter(|c| !c.is_control() || c.is_whitespace())
                                .take(512)
                                .collect::<String>()
                                .split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ");
                        }
                        packet.added.push(item);
                    }
                }
            }
            if l.GetAccessStatus()? != Access::Allowed {
                return Ok(());
            }
            if let Some(prev) = &last {
                packet.removed = prev
                    .keys()
                    .filter(|id| !now.contains_key(id))
                    .copied()
                    .collect();
            }
            last = Some(now);
            packet.added.sort_by_key(|n| (n.at, n.id));
            if tx.send(packet).is_err() {
                break;
            }
            // Heartbeat doubles as reconciliation for missed change callbacks.
            if events.1.is_some() {
                let _ = rx.recv_timeout(Duration::from_millis(1400));
            } else {
                std::thread::sleep(Duration::from_millis(480));
            }
        }
        Ok(())
    })
}

#[test]
#[ignore = "Requires notification access. Checks baseline and heartbeat without logging user data."]
fn live_baseline_and_heartbeat() {
    let (tx, rx) = sync_channel(2);
    std::thread::spawn(move || {
        let _ = listen(tx);
    });
    let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(first.baseline && first.added.is_empty() && first.removed.is_empty());
    let second = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!second.baseline);
}
