//! Spock stdio adapter for `onod::names`. Rex, the person, `ono-worker` and the clock
//! live here.
use ono_rex::{LabelError, WindowLabel};
use onod::names::{Era, Holds, Label, Names, Now, Stage, Write};
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead};

const MINUTE: u64 = 60_000;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Request {
    Reset,
    Step { action: String },
    Quit,
}
#[derive(Serialize)]
struct Answer {
    outcome: &'static str,
    state: View,
}
#[derive(Serialize)]
struct View {
    rex: bool,
    label: u8,
    window: u8,
    group: u8,
    other_first: bool,
    news: u8,
    news_label: u8,
    news_old: bool,
    request: u8,
    asked: u8,
    stray: bool,
    stray_label: u8,
    stage: u8,
    known_window: u8,
    holds: u8,
    agreed: u8,
    wanted: u8,
    renames: u32,
    untaken: bool,
    repeats: u8,
    waits: bool,
    lost_none: bool,
    lost_1: bool,
    lost_2: bool,
    lost_3: bool,
    lost_4: bool,
    acts: u8,
}

const NAMES: [&str; 5] = ["", "🔥 One", "Two", "A person's", "Another window's"];
fn label(number: u8) -> Label {
    (number != 0).then(|| NAMES[usize::from(number)].to_owned())
}
fn number(label: &Label) -> u8 {
    let name = label.as_deref().unwrap_or_default();
    NAMES.iter().position(|n| *n == name).unwrap() as u8
}

/// A label that somebody else gave.
struct News {
    at: WindowLabel,
    heard: bool,
}
struct Asked {
    write: Write,
    /// Rex's answer, once it has one.
    revision: Option<u64>,
    /// The event of it, if that comes after the answer.
    late: Option<WindowLabel>,
}

struct Driver {
    names: Names,
    awake: u64,
    era: Era,
    rex: bool,
    label: u8,
    window: u8,
    group: u8,
    revision: u64,
    other_first: bool,
    news: Option<News>,
    asked: Option<Asked>,
    stray: Option<Label>,
    refused: bool,
    /// The revision of the last answer.
    covered: u64,
    acts: u8,
}

impl Driver {
    fn opened(there: u8, beside: bool) -> Self {
        let mut driver = Self {
            names: Names::opened(label(1), beside),
            awake: MINUTE,
            era: Era {
                instance: "rex 1".into(),
                boot: "boot".into(),
            },
            rex: true,
            label: there,
            window: 1,
            group: 1,
            revision: 7,
            other_first: beside,
            news: None,
            asked: None,
            stray: None,
            refused: false,
            covered: 0,
            acts: 0,
        };
        driver.read();
        driver
    }

    fn at(&self) -> WindowLabel {
        WindowLabel {
            session: format!("session:{}", self.group),
            window: format!("window:{}", self.window),
            label: label(self.label),
            revision: self.revision,
        }
    }

    /// The engine reads as soon as it may.
    fn read(&mut self) {
        if self.rex && self.names.wants_read() {
            let at = self.at();
            let now = Now {
                awake_ms: self.awake,
                era: &self.era,
            };
            self.names.found(Some(at), self.other_first, now);
            self.refused = false;
        }
    }

    fn hear(&mut self, at: &WindowLabel) {
        let now = Now {
            awake_ms: self.awake,
            era: &self.era,
        };
        self.names.labeled(at, now);
    }

    /// Somebody else gives the window a label.
    fn relabel(&mut self, name: u8) {
        if self.label == name {
            return;
        }
        self.label = name;
        self.revision += 1;
        if self.rex {
            self.news = Some(News {
                at: self.at(),
                heard: false,
            });
        }
    }

    fn answer(&mut self, answer: Result<u64, LabelError<io::Error>>) {
        let now = Now {
            awake_ms: self.awake,
            era: &self.era,
        };
        self.names.answered(answer, now);
        self.news = self.news.take().filter(|news| !news.heard);
        if let Some(late) = self.asked.take().and_then(|asked| asked.late) {
            self.hear(&late);
        }
    }

    fn gap(&mut self) {
        self.rex = false;
        self.refused = false;
        self.news = None;
        if let Some(asked) = self.asked.take()
            && asked.revision.is_none()
        {
            self.stray = Some(asked.write.label);
        }
        self.names.gap(self.awake);
    }

    fn view(&self) -> View {
        let stored = self.names.stored();
        let lost = |number: u8| {
            stored.lost_labels.iter().any(|lost| {
                let can_come = lost.era == self.era && self.awake < lost.until_ms;
                can_come && lost.label == label(number)
            })
        };
        let covered = self.asked.as_ref().and_then(|asked| asked.revision);
        let window = self.names.window();
        View {
            rex: self.rex,
            label: self.label,
            window: self.window,
            group: self.group,
            other_first: self.other_first,
            news: match &self.news {
                None => 0,
                Some(news) => 1 + u8::from(news.heard),
            },
            news_label: self.news.as_ref().map_or(0, |news| number(&news.at.label)),
            news_old: self
                .news
                .as_ref()
                .is_some_and(|news| news.at.revision <= covered.unwrap_or(self.covered)),
            request: match &self.asked {
                None => 0,
                Some(asked) => 1 + u8::from(asked.revision.is_some()),
            },
            asked: self
                .asked
                .as_ref()
                .map_or(0, |asked| number(&asked.write.label)),
            stray: self.stray.is_some(),
            stray_label: self.stray.as_ref().map_or(0, number),
            stage: match stored.stage {
                Stage::Nothing => 0,
                Stage::Read => 1,
                Stage::Told => 2,
                Stage::ToldAfterRead => 3,
                Stage::Known => 4,
            },
            known_window: window
                .map_or(0, |id| id.strip_prefix("window:").unwrap().parse().unwrap()),
            holds: match stored.holds {
                Holds::Yes => 0,
                Holds::NotYet => 1,
                Holds::Guest => 2,
            },
            agreed: number(&stored.agreed),
            wanted: number(&stored.wanted),
            renames: stored.renames.min(6),
            untaken: stored.untaken,
            repeats: self.names.untaken().map_or(5, |(_, label)| number(label)),
            waits: self.refused,
            lost_none: lost(0),
            lost_1: lost(1),
            lost_2: lost(2),
            lost_3: lost(3),
            lost_4: lost(4),
            acts: self.acts,
        }
    }

    fn tell(&mut self, name: Label, taken: u32) {
        self.names.told(name, taken);
        self.read();
    }

    /// How many renames the worker has taken by its own account.
    fn taken(&self) -> u32 {
        match self.names.stored().stage {
            Stage::Nothing | Stage::Read => 1,
            _ => self.names.stored().renames,
        }
    }

    fn step(&mut self, action: &str) -> &'static str {
        let action = action.split_once("::").unwrap().1;
        let v = self.view();
        let may_act = v.acts < 3 && v.news == 0;
        let may_move = v.news == 0 && v.request == 0 && !v.stray;
        let pane_may_move = may_move && v.window == 1 && !v.other_first;
        let may_break = !(v.request == 1 && v.stray);
        match action {
            "person_gives_it_a_name" if may_act && v.label != 3 => self.act(3),
            "person_gives_it_the_agents_first_name" if may_act && v.label != 1 => self.act(1),
            "person_gives_it_the_agents_second_name" if may_act && v.label != 2 => self.act(2),
            "person_clears_it" if may_act && v.label != 0 => self.act(0),
            "pane_moves_to_a_new_window" if pane_may_move => self.pane_moves(0),
            "pane_moves_to_a_named_window" if pane_may_move => self.pane_moves(4),
            "window_moves_to_another_session" if may_move && v.group == 1 => {
                self.group = 2;
                self.revision = 1;
                self.covered = 0;
                self.moved();
            }
            "first_agent_leaves" if v.other_first && may_move => {
                self.other_first = false;
                self.moved();
            }
            "rex_carries_it_out" | "rex_carries_it_out_and_the_event_is_late" if v.request == 1 => {
                if self.label != v.asked {
                    self.label = v.asked;
                    self.revision += 1;
                }
                let event = self.at();
                let is_late = action != "rex_carries_it_out";
                if let Some(asked) = &mut self.asked {
                    asked.revision = Some(event.revision);
                    asked.late = is_late.then(|| event.clone());
                }
                if !is_late {
                    self.hear(&event);
                }
            }
            "rex_answers" if v.request == 2 => {
                let revision = self.asked.as_ref().and_then(|asked| asked.revision);
                self.covered = revision.unwrap();
                self.answer(Ok(self.covered));
            }
            "rex_refuses" if v.request == 1 => {
                self.refused = true;
                let gone = io::ErrorKind::NotFound.into();
                self.answer(Err(LabelError::Refused(gone)));
            }
            "rex_is_lost" if v.rex && may_break => self.gap(),
            "rex_is_back" if !v.rex => {
                self.rex = true;
                self.read();
            }
            "lost_request_is_carried_out" if v.stray && v.news == 0 => {
                self.stray = None;
                self.relabel(v.stray_label);
            }
            "lost_request_is_dropped" if v.stray => self.stray = None,
            "five_minutes_pass" if !v.stray => self.awake += 5 * MINUTE,
            "another_rex_has_the_tab" if !v.rex && !v.stray => self.era.instance += "1",
            "hear_the_event" if v.rex && v.news == 1 => {
                let Some(mut news) = self.news.take() else {
                    return "refused";
                };
                self.hear(&news.at);
                if self.asked.is_some() {
                    news.heard = true;
                    self.news = Some(news);
                }
            }
            "write" => match self.names.write(&self.era) {
                Some(write) if v.rex => {
                    self.asked = Some(Asked {
                        write,
                        revision: None,
                        late: None,
                    });
                }
                _ => return "refused",
            },
            "onod_restarts" if may_break => {
                let file = serde_json::to_vec(&self.names).unwrap();
                self.names = serde_json::from_slice(&file).unwrap();
                self.gap();
            }
            "older_onod_ran_in_between" if !v.stray && v.request == 0 && !v.other_first => {
                self.gap();
                self.names = serde_json::from_str("{}").unwrap();
            }
            "ono_calls_it_1" => self.tell(label(1), self.taken()),
            "ono_calls_it_2" => self.tell(label(2), self.taken()),
            "ono_calls_it_nothing" => self.tell(None, self.taken()),
            "ono_takes_the_rename" if v.untaken => self.tell(label(v.wanted), self.taken()),
            "ono_calls_it_2_too_early" if v.stage == 4 && v.renames > 0 => {
                self.tell(label(2), self.taken() - 1);
            }
            "another_tab_opens" => *self = Self::opened(1, false),
            "another_tab_opens_beside_an_agent" => *self = Self::opened(4, true),
            "another_tab_opens_beside_one_without_a_name" => *self = Self::opened(0, true),
            _ => return "refused",
        }
        "took"
    }

    fn act(&mut self, name: u8) {
        self.relabel(name);
        self.acts += 1;
    }

    fn pane_moves(&mut self, there: u8) {
        self.window = 2;
        self.label = there;
        self.revision += 1;
        self.moved();
    }

    fn moved(&mut self) {
        if self.rex {
            self.names.moved();
            self.read();
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut driver = Driver::opened(1, false);
    for line in io::stdin().lock().lines() {
        let outcome = match serde_json::from_str(&line?)? {
            Request::Quit => break,
            Request::Reset => {
                driver = Driver::opened(1, false);
                "took"
            }
            Request::Step { action } => driver.step(&action),
        };
        let state = driver.view();
        println!("{}", serde_json::to_string(&Answer { outcome, state })?);
    }
    Ok(())
}
