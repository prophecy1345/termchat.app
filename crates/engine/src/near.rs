//! ADR-091: messages between the primary phones of two contacts on one local
//! network, without the relay. The same Olm envelopes take another path:
//! what the contact has taken nearby never goes to the relay, and what is
//! still on the relay is never overtaken.

use super::*;
use crate::data::{Kept, NearOurs, NearTheirs};
use crate::nearby::{self, Bind, NearEvent, Pace, Peer, SharedBook, Spot};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use std::net::SocketAddr;
use termchat_core::proto::{NEAR_HELLO_TAGS, NEAR_LEVEL, NearFrame, NearHave, NearTag};
use tokio::task::JoinSet;

/// Days of tags in one `Near`; a new one goes when about half are left.
const TAG_DAYS: usize = 32;
const RENEW_DAYS: u32 = 14;
/// Envelopes kept for one contact, and their base64 bytes; as many again are
/// kept as copies for linked devices.
const MAX_KEPT: usize = 200;
const MAX_KEPT_BYTES: usize = 512 * 1024;
/// The longest a kept envelope gets in base64.
const LONGEST: usize = 24 * 1024;
/// How long the relay waits for a word that the contact took it nearby.
const HOLD: Duration = Duration::from_secs(3);
/// Phones seen on the network at once.
const MAX_FOUND: usize = 64;
/// Waits before the same phone is tried again.
const RETRY_LOST: Duration = Duration::from_secs(5);
const RETRY_MIN: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(600);
/// ADR-094: the device with the larger name waits this long for the other's
/// call, then calls too: a computer's firewall may have kept it out.
const SECOND_CALL: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 20 });
/// Seconds a changed `Near` waits for a contact, at random within.
const WAIT_MIN: u64 = 10;
const WAIT_MAX: u64 = 60;
/// Seconds before one the relay refused goes again.
pub(super) const REFUSED_WAIT: u64 = 600;

/// Nearby in this run; what must last is in `data::Near`.
pub(super) struct Nearby {
    on: bool,
    run: Option<Run>,
    links: BTreeMap<Ed25519Key, NearLink>,
    found: BTreeMap<String, Found>,
    /// `Near` messages on their way, by client id.
    telling: BTreeMap<u64, Ed25519Key>,
    /// Contacts whose messages stay queued until there is room to keep them.
    pub(super) behind: BTreeSet<Ed25519Key>,
    /// What each contact may still send: a new connection starts no new count.
    pace: Pace,
    /// The envelope being read came nearby, not from the relay.
    pub(super) receiving: bool,
    tx: Sender<NearEvent>,
    rx: Receiver<NearEvent>,
}

struct Run {
    /// Ours on the network, random for each start.
    name: String,
    port: u16,
    book: SharedBook,
    listening: tokio::task::AbortHandle,
    /// Our calls to other phones; they end with it.
    calls: JoinSet<()>,
    /// ADR-094: a computer's own search.
    #[cfg(not(target_os = "android"))]
    finder: Option<crate::mdns::Finder>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.listening.abort();
    }
}

struct NearLink {
    id: u64,
    tx: mpsc::UnboundedSender<NearFrame>,
    /// What they said they have; nothing goes before that.
    have: Option<Vec<NearHave>>,
    /// What we last said we have.
    told: Option<Vec<NearHave>>,
    /// What we sent on this link.
    sent: BTreeSet<([u8; 16], u64)>,
}

struct Found {
    spot: Spot,
    next: Instant,
    wait: Duration,
    busy: bool,
    turn: usize,
    /// Its name is the smaller one: it calls first.
    second: bool,
}

impl Nearby {
    pub(super) fn new(on: bool) -> Self {
        let (tx, rx) = mpsc::channel(64);
        Self {
            on,
            run: None,
            links: BTreeMap::new(),
            found: BTreeMap::new(),
            telling: BTreeMap::new(),
            behind: BTreeSet::new(),
            pace: Pace::default(),
            receiving: false,
            tx,
            rx,
        }
    }

    #[cfg(test)]
    pub(super) fn sent_to(&self, who: &Ed25519Key) -> usize {
        self.links[who].sent.len()
    }
}

fn today() -> u32 {
    u32::try_from(now() / 86_400).unwrap_or(u32::MAX)
}

fn random_tags(n: usize) -> Option<Vec<NearTag>> {
    let mut tags = vec![[0; 16]; n];
    for t in &mut tags {
        getrandom::fill(t).ok()?;
    }
    Some(tags)
}

fn tag_of(first_day: u32, tags: &[NearTag], day: u32) -> Option<NearTag> {
    tags.get(day.checked_sub(first_day)? as usize).copied()
}

/// When a changed `Near` goes: tests do not wait.
pub(super) fn due() -> u64 {
    let spread = getrandom::u64().unwrap_or(0) % (WAIT_MAX - WAIT_MIN + 1);
    now() + if cfg!(test) { 0 } else { WAIT_MIN + spread }
}

impl NearOurs {
    fn new() -> Option<Self> {
        let (secret, key) = nearby::new_key()?;
        Some(Self {
            secret: B64.encode(&secret[..]),
            key,
            // Yesterday's too: their clock may be behind.
            first_day: today().saturating_sub(1),
            tags: random_tags(TAG_DAYS + 1)?,
        })
    }

    fn days_left(&self) -> u32 {
        let end = (self.first_day).saturating_add(u32::try_from(self.tags.len()).unwrap_or(0));
        end.saturating_sub(today())
    }

    /// The days still to come stay as they are, so the set the contact has
    /// works until the new one arrives.
    fn renew(&mut self) -> Option<()> {
        let first = today().saturating_sub(1);
        // Made while the clock was ahead: no tag for today.
        if self.first_day > first {
            self.tags.clear();
        }
        let past = (first.saturating_sub(self.first_day) as usize).min(self.tags.len());
        self.tags.drain(..past);
        self.first_day = first;
        let fresh = random_tags((TAG_DAYS + 1).saturating_sub(self.tags.len()))?;
        self.tags.extend(fresh);
        Some(())
    }
}

impl Engine {
    /// Off tells the contacts who have our keys, and closes everything.
    /// Turned on, the app also calls [`Self::nearby_start`].
    pub fn set_nearby(&mut self, on: bool) {
        // Off again also ends what an app left on in the state.
        let left = self.data.contacts.iter().any(|c| c.near.ours.is_some());
        if on == self.near.on && (on || !left) {
            return;
        }
        self.near.on = on;
        if !on {
            self.nearby_stop();
            for c in &mut self.data.contacts {
                if c.near.ours.take().is_some() {
                    c.near.owed = true;
                    c.near.due = Some(due());
                }
            }
            self.near.telling.clear();
        }
        self.persist();
    }

    /// The contact's phone is here now, and we talk to it.
    pub fn nearby_with(&self, key: &Ed25519Key) -> bool {
        self.near.links.get(key).is_some_and(|l| l.have.is_some())
    }

    /// Listens on the local network: the name and port to announce there.
    /// Again, the same answer.
    pub fn nearby_start(&mut self) -> Result<(String, u16), String> {
        if !self.near.on {
            return Err("nearby is off in the settings".into());
        }
        if !self.is_primary() {
            return Err("nearby works on your main device".into());
        }
        if self.near.run.is_none() {
            let mut name = [0; 8];
            getrandom::fill(&mut name).map_err(|e| e.to_string())?;
            let listener = std::net::TcpListener::bind(("0.0.0.0", 0))
                .and_then(|l| l.set_nonblocking(true).map(|()| l))
                .and_then(tokio::net::TcpListener::from_std)
                .map_err(|e| format!("cannot listen on the local network: {e}"))?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let book = SharedBook::default();
            let listening = tokio::spawn(nearby::listen(listener, Arc::clone(&book), self.out()));
            self.near.run = Some(Run {
                name: name.iter().map(|b| format!("{b:02x}")).collect(),
                port,
                book,
                listening: listening.abort_handle(),
                calls: JoinSet::new(),
                #[cfg(not(target_os = "android"))]
                finder: None,
            });
            self.near_book();
        }
        let run = self.near.run.as_ref().ok_or("nearby did not start")?;
        Ok((run.name.clone(), run.port))
    }

    /// ADR-094: a computer listens, announces itself and looks around by
    /// itself. Again, nothing.
    #[cfg(not(target_os = "android"))]
    pub fn nearby_open(&mut self) -> Result<(), String> {
        let (name, port) = self.nearby_start()?;
        if self.near.run.as_ref().is_some_and(|r| r.finder.is_none()) {
            let found = crate::mdns::Finder::start(&name, port, self.out());
            match found {
                Ok(f) => (self.near.run.as_mut()).map_or((), |r| r.finder = Some(f)),
                Err(e) => {
                    self.nearby_stop();
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// After an unlock: as the setting says.
    #[cfg(not(target_os = "android"))]
    pub fn nearby_resume(&mut self) -> Result<(), String> {
        match self.near.on && self.is_primary() {
            true => self.nearby_open(),
            false => Ok(()),
        }
    }

    /// What a person reads before turning it on.
    #[cfg(not(target_os = "android"))]
    pub fn nearby_notice(&self) -> String {
        let tor = match self.data.tor {
            true => " Nearby goes directly, not through Tor.",
            false => "",
        };
        format!(
            "Messages to a contact on the same local network go straight to their device, also without the internet. Both of you need it on, and you must be contacts already.\n\nOther devices on that network will see that this computer has termchat.app. Many computers announce their own name there too, so the two can be put together.{tor}"
        )
    }

    /// Whether this computer listens and looks around now.
    pub fn nearby_running(&self) -> bool {
        self.near.run.is_some()
    }

    /// Stops listening and leaves everyone nearby.
    pub fn nearby_stop(&mut self) {
        self.near.run = None;
        self.near.links.clear();
        self.near.found.clear();
    }

    /// A phone announced itself on the local network. The one with the
    /// smaller name makes the connection, on a socket given to `bind` first;
    /// the other one calls later if that did not work.
    pub fn nearby_found(&mut self, name: &str, addrs: &[SocketAddr], bind: Option<Bind>) {
        self.near_found(name, addrs, bind, None);
    }

    fn near_found(
        &mut self,
        name: &str,
        addrs: &[SocketAddr],
        bind: Option<Bind>,
        from: Option<std::net::IpAddr>,
    ) {
        let addrs: Vec<SocketAddr> = (addrs.iter().copied())
            .filter(|a| nearby::local(a.ip()))
            .take(nearby::MAX_ADDRS)
            .collect();
        let Some(run) = self.near.run.as_ref().filter(|r| r.name != name) else {
            return;
        };
        let second = run.name.as_str() > name;
        let found = &mut self.near.found;
        if addrs.is_empty() || name.len() > 63 {
            return;
        }
        let spot = Spot { addrs, bind, from };
        if let Some(f) = found.get_mut(name) {
            f.spot = spot;
        } else if found.len() < MAX_FOUND {
            let f = Found {
                spot,
                next: Instant::now() + if second { SECOND_CALL } else { Duration::ZERO },
                wait: RETRY_MIN,
                busy: false,
                turn: 0,
                second,
            };
            found.insert(name.into(), f);
        }
    }

    /// It is not announced any more.
    pub fn nearby_gone(&mut self, name: &str) {
        self.near.found.remove(name);
    }

    fn out(&self) -> nearby::Out {
        let nowhere = Link {
            who: [0; 32],
            relay: String::new(),
        };
        nearby::Out {
            pace: Arc::clone(&self.near.pace),
            events: self.near.tx.clone(),
            wake: self.events_tx.clone(),
            wake_with: (nowhere, Event::Nearby),
        }
    }

    /// Someone nearby is for: an accepted contact of the main identity, from
    /// this account's primary device. Not an incognito contact: one phone on
    /// one network would tie two identities together.
    pub(super) fn near_person(&self, i: usize) -> bool {
        let c = &self.data.contacts[i];
        let person = !c.own && !c.notes && !c.ai && c.profile.is_none();
        person && !c.blocked && !c.left && self.is_primary() && !self.is_request(&c.key)
    }

    /// Both sides have nearby on and know each other's keys.
    fn near_ready(&self, i: usize) -> bool {
        let n = &self.data.contacts[i].near;
        self.near.on && n.ours.is_some() && n.theirs.is_some() && self.near_person(i)
    }

    /// What the relay took is kept until the contact says they have it.
    fn near_waits_for_word(&self, i: usize) -> bool {
        self.near_ready(i) || self.carry_ready(i) || self.lora_ready(i)
    }

    /// Whether a message with `body` to contact `i` is kept for nearby.
    /// Documents are not: their pieces would grow every save. With nearby off
    /// again it goes on while something kept waits: a newer message that got
    /// ahead of many older ones would cost Olm their keys.
    pub(super) fn near_keeps(&self, i: usize, body: &Body) -> bool {
        // ADR-098: a call needs the relay; it never goes into a file.
        !matches!(
            body,
            Body::File { .. }
                | Body::FilePart { .. }
                | Body::BookPart { .. }
                | Body::CallOffer { .. }
                | Body::CallAnswer { .. }
                | Body::CallEnd { .. }
                | Body::CallVideo { .. }
        ) && self.near_first(i)
    }

    fn near_first(&self, i: usize) -> bool {
        self.near_ready(i)
            || self.lora_ready(i)
            || self.carry_ready(i)
            || self.data.contacts[i].near.kept.iter().any(|k| !k.relayed)
    }

    /// As many envelopes wait for the contact as we keep: newer messages stay
    /// queued behind them. What keeps the link working still goes.
    pub(super) fn near_full(&self, i: usize) -> bool {
        let waiting = self.data.contacts[i].near.kept.iter();
        let waiting = waiting.filter(|k| !k.relayed && k.seq.is_some());
        over(waiting.clone(), LONGEST) || self.radio_full(i, waiting.count())
    }

    /// Pieces of documents wait while something kept has not been given to
    /// the relay: one that got ahead of many texts would cost Olm their keys,
    /// and one that sits in our memory would hold up everything nearby.
    pub(super) fn near_waits(&self, i: usize) -> bool {
        let c = &self.data.contacts[i];
        let live = (self.out_addr(i)).and_then(|a| self.live(&c.key, &a.relay_url));
        let Some(l) = live.filter(|l| l.connected) else {
            return self.near_first(i);
        };
        let mut kept = c.near.kept.iter().filter(|k| k.seq.is_some());
        kept.any(|k| !k.relayed && !l.handed.contains(&(c.key, k.client_id)))
    }

    /// Keeps an encrypted envelope, with the message of ours it carries and
    /// whether the radio may take it, saves, and sends it by whatever path is
    /// there.
    pub(super) fn near_keep(
        &mut self,
        i: usize,
        client_id: u64,
        seq: Option<([u8; 16], u64)>,
        (msg, air): (Option<u64>, data::Air),
        addr: Option<Addr>,
        envelope: &proto::Envelope,
    ) -> Result<(), String> {
        let envelope = B64.encode(envelope.encode());
        let chain = self.data.contacts[i].turns.chain;
        let kept = &mut self.data.contacts[i].near.kept;
        let copy = seq.is_none();
        // Room is made from what the relay took: most likely they have it by
        // now. A linked device that never comes loses its oldest copies.
        while over(
            kept.iter().filter(|k| k.seq.is_none() == copy),
            envelope.len(),
        ) {
            let old = |k: &Kept| k.seq.is_none() == copy && (copy || k.relayed);
            let Some(n) = kept.iter().position(old) else {
                break;
            };
            kept.remove(n);
        }
        kept.push(Kept {
            at: now(),
            client_id,
            seq,
            addr,
            msg,
            envelope,
            relayed: false,
            radio: false,
            air,
            chain,
            proved: false,
            since: Some(Instant::now()),
        });
        if !self.persist() {
            self.data.contacts[i].near.kept.pop();
            return Err(self.take_note());
        }
        self.near_send(i);
        self.near_relay(i);
        Ok(())
    }

    /// Gives the relay what it has not got yet, except what just went to the
    /// contact nearby: that has a moment to be confirmed.
    pub(super) fn near_relay(&mut self, i: usize) {
        let c = &self.data.contacts[i];
        if c.near.kept.iter().all(|k| k.relayed) || c.blocked || c.left {
            return;
        }
        let key = c.key;
        let sent = self.near.links.get(&key).map(|l| &l.sent);
        let held = |k: &Kept| {
            k.since.is_some_and(|t| t.elapsed() < HOLD)
                && (k.seq.as_ref()).is_some_and(|s| sent.is_some_and(|sent| sent.contains(s)))
        };
        let mut go = Vec::new();
        for k in c.near.kept.iter().filter(|k| !k.relayed && !held(k)) {
            let Some(to) = k.addr.as_ref().or(self.out_addr(i)) else {
                continue;
            };
            // A copy has no other path, so its link may hold it, in order.
            let up = self.live(&key, &to.relay_url).is_some_and(|l| {
                (l.connected || k.seq.is_none()) && !l.handed.contains(&(key, k.client_id))
            });
            if up && let Some(envelope) = opened(k) {
                let frame = ClientFrame::Send {
                    client_id: k.client_id,
                    send_id: to.send_id,
                    envelope,
                };
                go.push((to.relay_url.clone(), k.client_id, frame));
            }
        }
        for (relay, client_id, frame) in go {
            if let Some(l) = self.live_mut(&key, &relay) {
                l.handed.insert((key, client_id));
                let _ = l.relay.send(frame);
            }
        }
    }

    /// The relay answered `client_id`: it need not go there again.
    pub(super) fn near_relayed(&mut self, client_id: u64) {
        for i in 0..self.data.contacts.len() {
            let n = &mut self.data.contacts[i].near;
            let Some(k) = n.kept.iter().position(|k| k.client_id == client_id) else {
                continue;
            };
            n.kept[k].relayed = true;
            // A linked device's copy has no other path; without nearby,
            // files or the radio neither has anything else.
            if n.kept[k].seq.is_none() || !self.near_waits_for_word(i) {
                self.data.contacts[i].near.kept.remove(k);
            }
            let key = self.data.contacts[i].key;
            for l in self.links.values_mut() {
                l.handed.remove(&(key, client_id));
            }
            self.persist();
            return;
        }
    }

    /// Sends contact `i` nearby what they lack, in order. It stops at the
    /// first message that is only on the relay: Olm keeps few skipped keys,
    /// so going past it could lose it for good.
    fn near_send(&mut self, i: usize) {
        let c = &self.data.contacts[i];
        let Some(link) = self.near.links.get_mut(&c.key) else {
            return;
        };
        let Some(have) = &link.have else { return };
        let mut kept: BTreeMap<[u8; 16], BTreeMap<u64, &Kept>> = BTreeMap::new();
        let mut sessions = Vec::new();
        for k in &c.near.kept {
            if let Some((session, seq)) = k.seq {
                if !sessions.contains(&session) {
                    sessions.push(session);
                }
                kept.entry(session).or_default().insert(seq, k);
            }
        }
        for session in sessions {
            let Some(ours) = kept.get(&session) else {
                continue;
            };
            let (last, settled, missing) = (have.iter().find(|h| h.session == session))
                .map_or((0, 0, &[][..]), |h| (h.last, h.settled, &h.missing[..]));
            let end = ours.last_key_value().map_or(0, |(seq, _)| *seq);
            for seq in missing.iter().copied().chain(last.saturating_add(1)..=end) {
                match ours.get(&seq) {
                    Some(k) => {
                        if !link.sent.insert((session, seq)) {
                            continue;
                        }
                        if let Some(envelope) = opened(k) {
                            let _ = link.tx.send(NearFrame::Envelope(envelope));
                        }
                    }
                    // The relay went past it: it is lost, not on its way.
                    None if seq <= settled => {}
                    None => break,
                }
            }
        }
    }

    /// They told us what they have: that is delivered, the rest can go.
    pub(super) fn near_they_have(&mut self, i: usize, have: Vec<NearHave>) {
        let got = |k: &Kept| {
            k.seq.is_some_and(|(session, seq)| {
                (have.iter())
                    .any(|h| h.session == session && seq <= h.last && !h.missing.contains(&seq))
            })
        };
        let c = &self.data.contacts[i];
        // Lacking when we sent it on this link; the relay may have it too.
        let link = self.near.links.get(&c.key);
        let here = |k: &Kept| (k.seq).is_some_and(|s| link.is_some_and(|l| l.sent.contains(&s)));
        let taken: Vec<(u64, Option<u64>, bool)> = (c.near.kept.iter().filter(|k| got(k)))
            .map(|k| (k.client_id, k.msg, here(k)))
            .collect();
        for (client_id, ..) in &taken {
            self.answered(*client_id);
        }
        let c = &mut self.data.contacts[i];
        for m in c.messages.iter_mut().filter(|m| m.mine) {
            m.nearby |= (taken.iter()).any(|(_, msg, here)| *here && msg.is_some() && m.id == *msg);
            let theirs = |(id, msg, _): &(u64, Option<u64>, bool)| match m.status {
                Status::Sending(sending) => sending == *id,
                // Theirs after all, though the relay had refused it.
                Status::Failed(_) => msg.is_some() && m.id == *msg,
                _ => false,
            };
            if taken.iter().any(theirs) {
                m.mark_sent();
            }
        }
        for d in (c.messages.iter_mut()).filter_map(|m| m.file.as_mut()?.carry.as_mut()) {
            d.key_there |= d.key_id.is_some_and(|k| taken.iter().any(|t| t.0 == k));
        }
        c.near.kept.retain(|k| !got(k));
        if let Some(l) = self.near.links.get_mut(&c.key) {
            l.have = Some(have);
            // Only what is still kept can go twice (audit 2026-12-23, finding 18).
            let kept: BTreeSet<_> = c.near.kept.iter().filter_map(|k| k.seq).collect();
            l.sent.retain(|s| kept.contains(s));
        }
        // One save for the marks and for what is kept no more.
        if !taken.is_empty() {
            self.persist();
        }
        for (client_id, ..) in taken {
            self.goodbye_done(Some(client_id));
        }
        self.near_send(i);
    }

    /// Tells the contact on the link what we have, once it is saved and if it
    /// changed since; whatever path it came by.
    pub(super) fn near_have(&mut self, key: &Ed25519Key) {
        let Some(slot) = self
            .slot_for(key)
            .filter(|_| self.near.links.contains_key(key))
        else {
            return;
        };
        if self.save_failed || !self.unsaved.is_empty() {
            let later = Unsaved::Near(*key);
            if !self.unsaved.contains(&later) {
                self.unsaved.push(later);
            }
            return;
        }
        let have = self.core_at(slot).progress(key);
        if let Some(l) = self.near.links.get_mut(key)
            && l.told.as_ref() != Some(&have)
        {
            let _ = l.tx.send(NearFrame::Have(have.clone()));
            l.told = Some(have);
        }
    }

    /// Called once for every event, so the callers keep their own pace; a few
    /// more than one, for those whose call was cut off with their connection.
    pub(super) fn near_events(&mut self, observe: &mut dyn FnMut(Ed25519Key, &str)) {
        for _ in 0..4 {
            let Ok(ev) = self.near.rx.try_recv() else {
                return;
            };
            match ev {
                NearEvent::Up { who, id, tx } => {
                    // Without a link of ours the task lets go by itself.
                    if self.index(&who).is_some_and(|i| self.near_ready(i))
                        && self.near.run.is_some()
                    {
                        let link = NearLink {
                            id,
                            tx,
                            have: None,
                            told: None,
                            sent: BTreeSet::new(),
                        };
                        self.near.links.insert(who, link);
                        self.near_have(&who);
                    }
                }
                NearEvent::Frame { who, id, frame } => {
                    let Some(i) = self.index(&who).filter(|_| self.near_link_is(&who, id)) else {
                        continue;
                    };
                    match frame {
                        NearFrame::Have(have) => self.near_they_have(i, have),
                        NearFrame::Envelope(envelope) => {
                            self.near_receive(who, &envelope, observe);
                        }
                        NearFrame::Ping => {}
                    }
                }
                NearEvent::Down { who, id } => {
                    if self.near_link_is(&who, id) {
                        self.near.links.remove(&who);
                        // They may not get through to us again.
                        let soon = Instant::now() + SECOND_CALL;
                        for f in self.near.found.values_mut().filter(|f| f.second) {
                            f.next = f.next.min(soon);
                        }
                        // What was not confirmed does not wait any longer.
                        if let Some(i) = self.index(&who) {
                            self.near_relay(i);
                        }
                    }
                }
                #[cfg(not(target_os = "android"))]
                NearEvent::Found { name, addrs, from } => {
                    self.near_found(&name, &addrs, None, Some(from));
                }
                #[cfg(not(target_os = "android"))]
                NearEvent::Gone { name } => self.nearby_gone(&name),
                NearEvent::Over { name, known } => {
                    if let Some(f) = self.near.found.get_mut(&name) {
                        f.busy = false;
                        f.turn += NEAR_HELLO_TAGS;
                        f.wait = match known {
                            true => RETRY_LOST,
                            false => (f.wait * 2).clamp(RETRY_MIN, RETRY_MAX),
                        };
                        f.next = Instant::now() + f.wait;
                    }
                }
            }
        }
    }

    fn near_link_is(&self, who: &Ed25519Key, id: u64) -> bool {
        self.near.links.get(who).is_some_and(|l| l.id == id)
    }

    fn near_receive(
        &mut self,
        who: Ed25519Key,
        envelope: &proto::Envelope,
        observe: &mut dyn FnMut(Ed25519Key, &str),
    ) {
        self.near.receiving = true;
        let saved = self.receive(who, envelope, observe);
        self.near.receiving = false;
        let later = Unsaved::Near(who);
        match saved {
            true => self.near_have(&who),
            false if !self.unsaved.contains(&later) => self.unsaved.push(later),
            false => {}
        }
        for device in std::mem::take(&mut self.restarts) {
            self.reshare_after_restart(device);
        }
    }

    /// Contact `i`'s keys and tags, or that they turned nearby off.
    pub(super) fn near_heard(
        &mut self,
        i: usize,
        key: [u8; 32],
        first_day: u32,
        tags: Vec<NearTag>,
    ) {
        if !self.near_person(i) {
            return;
        }
        // Random tags do not meet by chance: these were overheard from another
        // contact, to stand in their place.
        let others = self.data.contacts.iter().enumerate();
        let taken = (others.filter(|(o, _)| *o != i))
            .filter_map(|(_, c)| c.near.theirs.as_ref())
            .any(|t| t.tags.iter().any(|t| tags.contains(t)));
        if taken {
            return;
        }
        let n = &mut self.data.contacts[i].near;
        let before = n.theirs.take().map(|t| t.key);
        if tags.is_empty() {
            let who = self.data.contacts[i].key;
            self.near.links.remove(&who);
            return;
        }
        n.theirs = Some(NearTheirs {
            key,
            first_day,
            tags,
        });
        // New to them, or they started over (a restore, a block lifted): they
        // may not have ours. The same key again asks for nothing.
        if before != Some(key) && n.ours.is_some() {
            n.owed = true;
            n.due = Some(due());
            // One on its way went to keys they no longer have.
            let who = self.data.contacts[i].key;
            self.near.telling.retain(|_, k| *k != who);
        }
        // Someone to look for: every phone here may be theirs.
        for f in self.near.found.values_mut().filter(|f| !f.busy) {
            f.next = Instant::now()
                + if f.second {
                    SECOND_CALL
                } else {
                    Duration::ZERO
                };
        }
    }

    /// Sends contact `i` our `Near` if they have not heard it.
    pub(super) fn near_tell(&mut self, i: usize) -> Result<(), String> {
        let c = &self.data.contacts[i];
        let key = c.key;
        let going = self.near.telling.values().any(|k| *k == key);
        if !c.near.owed || going || c.understands < NEAR_LEVEL || !self.near_person(i) {
            return Ok(());
        }
        let body = match &c.near.ours {
            Some(o) => Body::Near {
                tls_key: o.key,
                first_day: o.first_day,
                tags: o.tags.clone(),
            },
            None => Body::Near {
                tls_key: [0; 32],
                first_day: 0,
                tags: Vec::new(),
            },
        };
        self.data.contacts[i].near.due = None;
        let id = self.transmit(&key, body)?;
        self.near.telling.insert(id, key);
        Ok(())
    }

    pub(super) fn near_told(&mut self, client_id: u64) {
        if let Some(key) = self.near.telling.remove(&client_id)
            && let Some(i) = self.index(&key)
        {
            self.data.contacts[i].near.owed = false;
            self.persist();
        }
    }

    /// The relay refused `client_id` for good. A `Near` goes again later.
    pub(super) fn near_refused(&mut self, client_id: u64) {
        if let Some(key) = self.near.telling.remove(&client_id)
            && let Some(i) = self.index(&key)
        {
            self.data.contacts[i].near.due = Some(now() + REFUSED_WAIT);
        }
        self.near_relayed(client_id);
    }

    pub(super) fn near_tick(&mut self) {
        let mut changed = false;
        let old = now().saturating_sub(proto::QUEUE_TTL_DAYS * 86_400);
        for i in 0..self.data.contacts.len() {
            let c = &self.data.contacts[i];
            if c.near.is_empty() && !self.near.on && !self.near.behind.contains(&c.key) {
                continue;
            }
            if !self.near_person(i) {
                changed |= !self.data.contacts[i].near.is_empty();
                let near = std::mem::take(&mut self.data.contacts[i].near);
                for k in near.kept.iter().filter(|k| !k.relayed) {
                    self.set_status(k.client_id, Status::Failed("not sent".into()));
                }
                continue;
            }
            let on = self.near.on;
            let keeps = on || self.near_waits_for_word(i);
            let devices: Vec<Addr> = (self.copies_of(i).into_iter()).map(|(_, a)| a).collect();
            let n = &mut self.data.contacts[i].near;
            // The relay has given up on these, or the device is gone.
            let before = n.kept.len();
            n.kept.retain(|k| match &k.addr {
                Some(to) => devices.contains(to) && k.at > old,
                None => !k.relayed || (keeps && k.at > old),
            });
            changed |= n.kept.len() != before;
            let new = match &mut n.ours {
                _ if !on => false,
                None => {
                    n.ours = NearOurs::new();
                    n.ours.is_some()
                }
                Some(o) if o.days_left() < RENEW_DAYS || o.first_day > today() => {
                    o.renew().is_some()
                }
                Some(_) => false,
            };
            if new {
                (n.owed, n.due) = (true, Some(due()));
                changed = true;
                // The answer to an older one says nothing about this.
                let key = self.data.contacts[i].key;
                self.near.telling.retain(|_, k| *k != key);
            }
            let c = &self.data.contacts[i];
            let due = c.near.owed && c.near.due.is_none_or(|t| t <= now());
            let going = self.near.telling.values().any(|k| *k == c.key);
            if due && !going && c.understands >= NEAR_LEVEL && self.has_session(&c.key) {
                self.flush(i);
            }
            self.near_relay(i);
            let key = self.data.contacts[i].key;
            if self.near.behind.contains(&key) && !self.near_full(i) {
                self.near.behind.remove(&key);
                self.flush(i);
            }
        }
        if changed {
            self.persist();
        }
        // Deleted, blocked, or one side turned it off: the task closes its end.
        let ready: BTreeSet<Ed25519Key> = (0..self.data.contacts.len())
            .filter(|&i| self.near.links.contains_key(&self.data.contacts[i].key))
            .filter(|&i| self.near_ready(i))
            .map(|i| self.data.contacts[i].key)
            .collect();
        self.near.links.retain(|key, _| ready.contains(key));
        // The relay brought something meanwhile, in a chat or a group.
        for key in self.near.links.keys().copied().collect::<Vec<_>>() {
            self.near_have(&key);
        }
        if self.near.run.is_some() && !self.is_primary() {
            // Linked to another device meanwhile.
            self.nearby_stop();
        }
        #[cfg(not(target_os = "android"))]
        if let Some(run) = &mut self.near.run
            && run.finder.as_ref().is_some_and(|f| f.worn_out())
        {
            run.finder = None;
            let _ = self.nearby_open();
        }
        if self.near.run.is_some() {
            self.near_book();
            self.near_dial();
        }
    }

    /// Who may connect now, for the listener and our own calls.
    fn near_book(&mut self) {
        let day = today();
        if self
            .data
            .near_filler
            .as_ref()
            .is_none_or(|(d, _)| *d != day)
        {
            self.data.near_filler = random_tags(NEAR_HELLO_TAGS).map(|t| (day, t));
            self.persist();
        }
        let ready = (0..self.data.contacts.len()).filter(|&i| self.near_ready(i));
        let mut peers: Vec<(u64, Peer)> = ready
            .filter_map(|i| {
                let c = &self.data.contacts[i];
                let (ours, theirs) = (c.near.ours.as_ref()?, c.near.theirs.as_ref()?);
                let days = day.saturating_sub(1)..=day.saturating_add(1);
                let peer = Peer {
                    who: c.key,
                    secret: Zeroizing::new(B64.decode(&ours.secret).ok()?),
                    pin: theirs.key,
                    show: tag_of(ours.first_day, &ours.tags, day)?,
                    expect: days
                        .filter_map(|d| tag_of(theirs.first_day, &theirs.tags, d))
                        .collect(),
                };
                Some((c.messages.last().map_or(0, |m| m.at), peer))
            })
            .collect();
        // More than a hello holds: the latest chats first.
        peers.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let Some(run) = &self.near.run else { return };
        let mut book = run.book.lock().unwrap_or_else(PoisonError::into_inner);
        book.peers = peers.into_iter().map(|(_, p)| p).collect();
        book.filler = (self.data.near_filler.as_ref()).map_or_else(Vec::new, |(_, t)| t.clone());
    }

    fn near_dial(&mut self) {
        let out = self.out();
        let Some(run) = &mut self.near.run else {
            return;
        };
        while run.calls.try_join_next().is_some() {}
        // Nobody to look for: say nothing to anyone.
        if (run.book.lock().unwrap_or_else(PoisonError::into_inner))
            .peers
            .is_empty()
        {
            return;
        }
        let t = Instant::now();
        for (name, f) in &mut self.near.found {
            if !f.busy && f.next <= t {
                f.busy = true;
                let (spot, book) = (f.spot.clone(), Arc::clone(&run.book));
                // A second call must not replace a link that works.
                let skip = match f.second {
                    true => self.near.links.keys().copied().collect(),
                    false => Vec::new(),
                };
                let dial = nearby::dial(name.clone(), spot, book, f.turn, skip, out.clone());
                run.calls.spawn(dial);
            }
        }
    }
}

/// Whether `kept` and one more of `next` bytes are more than we keep.
fn over<'a>(kept: impl Iterator<Item = &'a Kept>, next: usize) -> bool {
    let (n, bytes) = kept.fold((0, 0), |(n, sum), k| (n + 1, sum + k.envelope.len()));
    n >= MAX_KEPT || bytes + next > MAX_KEPT_BYTES
}

pub(super) fn opened(k: &Kept) -> Option<proto::Envelope> {
    proto::Envelope::decode(&B64.decode(&k.envelope).ok()?).ok()
}

#[cfg(test)]
#[path = "near_tests.rs"]
pub(super) mod tests;
