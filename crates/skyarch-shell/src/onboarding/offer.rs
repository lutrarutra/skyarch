//! What was skipped in the setup for want of a network is offered once, by a line in the
//! conversation, when the computer is online. This finds out when that is, without a window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::{gio, glib};
use skyarch_setup::first::{Driver, Facts};
use skyarch_system::network::{Internet, Manager};
use skyarch_system::voice::{Told, Voice, Voice1};

use super::setup::agent_facts;
use crate::watch::Agent;

type Ready = Box<dyn FnOnce(Facts)>;

/// Follows the system until all it has to know is known and there is a network.
pub struct Waiting {
    facts: Cell<Facts>,
    /// Taken once it has called.
    ready: RefCell<Option<Ready>>,
}

impl Waiting {
    /// Calls `ready` once. Follows as long as it is kept.
    pub fn new(ready: impl FnOnce(Facts) + 'static) -> Rc<Waiting> {
        let waiting = Rc::new(Waiting {
            facts: Cell::new(Facts {
                graphics: Driver::here(),
                ..Facts::default()
            }),
            ready: RefCell::new(Some(Box::new(ready))),
        });
        let this = Rc::downgrade(&waiting);
        glib::spawn_future_local(async move {
            let opened = gio::spawn_blocking(|| Manager::system().map(|m| m.watch())).await;
            // Without NetworkManager there is nobody to say when.
            let Ok(Ok(networks)) = opened else { return };
            while let Ok(read) = networks.recv().await {
                let Some(this) = this.upgrade() else { return };
                if let Ok(networks) = read {
                    this.learn(|facts| {
                        facts.online = Some(networks.internet == Internet::Full);
                    });
                }
            }
        });
        let this = Rc::downgrade(&waiting);
        glib::spawn_future_local(async move {
            let opened = gio::spawn_blocking(|| Voice1::default().follow()).await;
            let Ok(Ok(told)) = opened else { return };
            while let Ok(told) = told.recv().await {
                let Some(this) = this.upgrade() else { return };
                if let Told::Now(now) = told {
                    this.learn(|facts| facts.voice_told(now.as_deref()));
                }
            }
        });
        waiting
    }

    pub fn show_agent(&self, agent: &Agent) {
        self.learn(|facts| agent_facts(agent, facts));
    }

    fn learn(&self, change: impl FnOnce(&mut Facts)) {
        let mut facts = self.facts.get();
        change(&mut facts);
        self.facts.set(facts);
        if facts.all_known() && facts.online == Some(true) {
            let ready = self.ready.borrow_mut().take();
            if let Some(ready) = ready {
                ready(facts);
            }
        }
    }
}
