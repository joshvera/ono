//! A tab that may still have text of ours in its composer, and one whose composer was not
//! empty when a prompt was to be pasted. onod looks until they can be used again. Only a
//! person's `clear` deletes anything.
use crate::delivery::{input::READ_MS, *};

/// No event says that a composer has become empty.
pub(super) const LOOK_AGAIN_MS: u64 = 2000;
/// Longer than any agent took to show the turn of a prompt it had taken.
const SECOND_LOOK_MS: u64 = 1000;
/// How often the keys are sent before a clear has failed.
const ROUNDS: u8 = 12;
const ROUND_MS: u64 = 2500;
/// Between two looks after the keys.
const SETTLING_MS: u64 = 120;

impl Session {
    /// Nothing of ours is left in the tab, so it can take the next prompt.
    pub(super) fn free(&mut self) -> io::Result<()> {
        let settled = self.unsent().filter(|_| self.looks.settles).cloned();
        let cleared = self.emptying.take().map(|e| e.key);
        self.slot = Slot::Free;
        self.freeing = Freeing::default();
        self.looks = Looks::default();
        self.pasted = None;
        self.refresh()?;
        let gate_open = self.gate;
        if let Some(key) = settled {
            self.acknowledged(&key);
            self.answers.push(HostReport::Settled { key, gate_open });
        }
        if let Some(key) = cleared {
            self.answers.push(HostReport::Cleared { key, gate_open });
        }
        Ok(())
    }
    /// The worker knows that this attempt was given up on.
    fn acknowledged(&mut self, key: &Unresolved) {
        if let Some(r) = self.entry_mut(key)
            && r.result.is_given_up()
        {
            r.ack = true;
        }
    }
    /// The message is settled. The tab has to wait, but a `read` is not asked for twice.
    fn settled(&mut self, key: &Unresolved, read: bool) {
        if matches!(&self.slot, Slot::Unconfirmed(k) | Slot::Dirty(k) if k == key) {
            self.slot = Slot::Dirty(key.clone());
            self.freeing.read |= read;
            self.looks = Looks::default();
        }
        self.acknowledged(key);
    }
    /// The first look was good and a later one is not.
    fn settle_without_freeing(&mut self) {
        if self.looks.settles
            && let Some(key) = self.unsent().cloned()
        {
            self.settled(&key, true);
            let gate_open = false;
            self.answers.push(HostReport::Settled { key, gate_open });
        }
    }
    fn clear_fails(&mut self) {
        if let Some(Emptying { key, .. }) = self.emptying.take() {
            self.answers.push(HostReport::ClearFailed { key });
        }
    }
    /// Nobody can look at the tab for now.
    pub(super) fn lose_sight(&mut self) {
        self.settle_without_freeing();
        self.clear_fails();
        self.looks = Looks::default();
    }
    /// The tab is no longer held, though onod did not free it. A clear for it is out of date.
    pub(super) fn stop_looking(&mut self) {
        self.settle_without_freeing();
        self.freeing = Freeing::default();
        self.looks = Looks::default();
        if let Some(Emptying { key, .. }) = self.emptying.take() {
            let gate_open = false;
            self.answers.push(HostReport::Cleared { key, gate_open });
        }
    }
}

impl Log {
    pub(super) fn composer_is_empty(
        &self,
        id: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> bool {
        self.sees_empty_composer(id, tab, clock) == Some(true)
    }
    /// None if Rex does not show it.
    pub(super) fn sees_empty_composer(
        &self,
        id: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> Option<bool> {
        let harness = self.session(id).ok()?.harness();
        let screen = tab.screen(clock.awake_ms().saturating_add(READ_MS))?;
        Some(screen.is_empty_composer(harness))
    }
    /// Whether the agent rests, with every event up to the read handled.
    fn rests(&mut self, id: &str, tab: &mut impl Tab, clock: &impl Clock) -> io::Result<bool> {
        let deadline = clock.awake_ms().saturating_add(READ_MS);
        let read = self.checked_read(id, tab, clock, deadline)?;
        Ok(read.is_ok() && self.session(id)?.program_busy().is_none())
    }

    /// Settles the message. None if the answer has to wait for a second look at the tab.
    pub fn settle(
        &mut self,
        settle: Settle,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<Option<HostReport>> {
        let key = Unresolved {
            message: settle.message,
            session: settle.session,
            attempt: settle.attempt,
        };
        let id = &key.session.clone();
        let read = settle.action == SettleAction::Read;
        let names_the_tab = |s: &Session| s.is_held() && s.unsent() == Some(&key);
        if read && names_the_tab(self.session(id)?) {
            if self.session(id)?.looks.settles {
                return Ok(None);
            }
            let good = self.rests(id, tab, clock)? && self.composer_is_empty(id, tab, clock);
            if good && names_the_tab(self.session(id)?) {
                let now = clock.awake_ms();
                self.remember(id, |s| {
                    s.looks = Looks {
                        first_good: Some(now),
                        next: now.saturating_add(SECOND_LOOK_MS),
                        settles: true,
                    }
                })?;
                return Ok(None);
            }
        }
        self.update(id, |s| {
            s.settled(&key, read);
            s.refresh()?;
            let gate_open = s.gate;
            Ok(Some(HostReport::Settled { key, gate_open }))
        })
    }

    /// Frees a tab whose person says that nothing is about to start in it. None if the
    /// answer has to wait until the composer of a dirty one is empty.
    pub fn clear(&mut self, key: Clear) -> io::Result<Option<HostReport>> {
        let (id, attempt, state, hold) = match &key {
            Clear::Attempt(k) => (&k.session, Some(&k.attempt), k.state, None),
            Clear::Hold(k) => (&k.session, None, None, Some(&k.hold)),
            Clear::Both(k) => (&k.session, Some(&k.attempt), k.state, Some(&k.hold)),
        };
        let meant = |s| state.is_none_or(|state| state == s);
        self.update(id, |s| {
            let mut waits = false;
            match &s.slot {
                Slot::Submitted { key, .. }
                    if Some(&key.attempt) == attempt && meant(AttemptState::Submitted) =>
                {
                    // Its turn was never seen to start, so Esc may have taken the prompt back.
                    s.forget_injected();
                    s.slot = Slot::Free;
                    s.expecting = None;
                    s.pasted = None;
                }
                Slot::Dirty(k) if Some(&k.attempt) == attempt && meant(AttemptState::Dirty) => {
                    waits = true;
                    if s.emptying.as_ref().is_none_or(|e| e.key != key) {
                        // The newer one takes the place of one that is still under way.
                        s.clear_fails();
                        s.emptying = Some(Emptying {
                            key: key.clone(),
                            rounds: 0,
                            empty: 0,
                            look_at: 0,
                            round_ends: 0,
                        });
                    }
                }
                _ => {}
            }
            if hold.is_some() && hold == s.hold.as_ref() {
                s.hold = None;
                s.wipe = None;
            }
            s.refresh()?;
            if waits && s.closing {
                // Nobody can look at it, so the person has to ask again.
                s.emptying = None;
                return Ok(Some(HostReport::ClearFailed { key: key.clone() }));
            }
            let gate_open = s.gate;
            Ok((!waits).then(|| HostReport::Cleared {
                key: key.clone(),
                gate_open,
            }))
        })
    }

    /// Looks at a held tab when it is time to.
    pub(super) fn tend_held(
        &mut self,
        id: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<()> {
        let now = clock.awake_ms();
        let s = self.session(id)?;
        if let Some(emptying) = s.emptying.clone() {
            return self.go_on_emptying(id, emptying, tab, clock);
        }
        let looks = s.looks;
        if !s.frees_itself() && !looks.settles {
            return Ok(());
        }
        if s.program_busy().is_some() {
            if looks.settles {
                return self.update(id, |s| {
                    s.settle_without_freeing();
                    Ok(())
                });
            }
            return self.remember(id, |s| s.looks = Looks::default());
        }
        if now < looks.next {
            return Ok(());
        }
        let good = self.rests(id, tab, clock)? && self.composer_is_empty(id, tab, clock);
        // An event can have changed everything meanwhile.
        if !self.session(id)?.is_held() {
            return Ok(());
        }
        match looks.first_good {
            Some(_) if good => self.update(id, Session::free),
            None if good => self.remember(id, |s| {
                s.looks.first_good = Some(now);
                s.looks.next = now.saturating_add(SECOND_LOOK_MS);
            }),
            _ if looks.settles => self.update(id, |s| {
                s.settle_without_freeing();
                Ok(())
            }),
            _ => self.remember(id, |s| {
                s.looks.first_good = None;
                s.looks.next = now.saturating_add(LOOK_AGAIN_MS);
            }),
        }
    }

    fn go_on_emptying(
        &mut self,
        id: &str,
        mut emptying: Emptying,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<()> {
        let now = clock.awake_ms();
        let fails = |s: &mut Session| {
            s.clear_fails();
            Ok(())
        };
        let begins = emptying.rounds == 0;
        if !begins && now < emptying.look_at {
            return Ok(());
        }
        let empty = !begins && self.composer_is_empty(id, tab, clock);
        emptying.empty = if empty { emptying.empty + 1 } else { 0 };
        let done = emptying.empty == 2;
        let again = !begins && !empty && now >= emptying.round_ends;
        if again && emptying.rounds == ROUNDS {
            return self.update(id, fails);
        }
        if begins || again || done {
            let rests = self.rests(id, tab, clock)?;
            if !matches!(self.session(id)?.slot, Slot::Dirty(_)) {
                return Ok(());
            }
            if !rests {
                return self.update(id, fails);
            }
            if done {
                return self.update(id, Session::free);
            }
            tab.delete_text();
            emptying.rounds += 1;
            emptying.round_ends = now.saturating_add(ROUND_MS);
        }
        emptying.look_at = now.saturating_add(SETTLING_MS);
        self.remember(id, |s| s.emptying = Some(emptying))
    }

    /// Looks whether the person has sent or deleted what kept a prompt from being pasted.
    pub(super) fn tend_refusal(
        &mut self,
        id: &str,
        tab: &mut impl Tab,
        clock: &impl Clock,
    ) -> io::Result<()> {
        let now = clock.awake_ms();
        let waits = |s: &Session| s.busy() == Some(BusyState::Composer);
        let s = self.session(id)?;
        if !waits(s) || now < s.refused_look_at {
            return Ok(());
        }
        let good = self.rests(id, tab, clock)? && self.composer_is_empty(id, tab, clock);
        if good && waits(self.session(id)?) {
            return self.update(id, |s| {
                s.refused = false;
                s.refresh()
            });
        }
        self.remember(id, |s| {
            s.refused_look_at = now.saturating_add(LOOK_AGAIN_MS);
        })
    }
}
