//! API keys in the system keyring, through the freedesktop Secret Service on the session bus
//! (GNOME Keyring, KWallet, KeePassXC): never in a file of ours.
//!
//! A key is an item with the attributes `xdg:schema = ai.skyarch.ApiKey` and `server = <id>`,
//! in the default collection. One of a service also has the scheme, host and port it was given for (`address`,
//! [`crate::origin`]) and goes to no other ([`Keyring::get_for`]), since the list of services is a file that other
//! programs can write. Of a service without a key that isn't on this computer, an item `confirmed:<id>` says which
//! address the person confirmed.
//!
//! The session is `plain`: the secret crosses the session bus, which
//! only this user's processes can read, as it does for libsecret's own callers by default on a
//! local bus. A locked collection is unlocked through the service's own prompt.

use std::collections::HashMap;
use std::time::Duration;

use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

use crate::{Error, NO_KEYRING, Result, Server, Unsent, origin, standing};

/// What a Hugging Face token is kept as. No service can have the name.
pub const HUGGING_FACE: &str = "huggingface";
const SERVICE: &str = "org.freedesktop.secrets";
const PATH: &str = "/org/freedesktop/secrets";
const SECRETS: &str = "org.freedesktop.Secret.Service";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const ITEM: &str = "org.freedesktop.Secret.Item";
const PROMPT: &str = "org.freedesktop.Secret.Prompt";
const SCHEMA: &str = "ai.skyarch.ApiKey";
/// Of what skyarch seals its own files with ([`Keyring::seal`]).
const SEAL_SCHEMA: &str = "ai.skyarch.Seal";
/// How long the person has to answer the keyring's unlock prompt.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

/// `(session, parameters, value, content type)`, the Secret Service's secret.
type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

/// A session with the Secret Service.
#[derive(Debug)]
pub struct Keyring {
    bus: Connection,
    session: OwnedObjectPath,
}

impl Keyring {
    /// Opens a session; fails when there is no Secret Service on the session bus.
    pub fn open() -> Result<Keyring> {
        let opened = Connection::session().map_err(Error::from).and_then(|bus| {
            let opened = call(
                &bus,
                PATH,
                SECRETS,
                "OpenSession",
                &("plain", Value::from("")),
            );
            let (_, session): (OwnedValue, OwnedObjectPath) = opened?;
            Ok(Keyring { bus, session })
        });
        opened.map_err(|_| Error::NotSent(NO_KEYRING.into()))
    }

    fn attributes(server: &str) -> HashMap<&str, &str> {
        HashMap::from([("xdg:schema", SCHEMA), ("server", server)])
    }

    /// The items with the key for `server`, those that can be read first, and whether each is locked.
    fn items(&self, server: &str) -> Result<Vec<(OwnedObjectPath, bool)>> {
        let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) = call(
            &self.bus,
            PATH,
            SECRETS,
            "SearchItems",
            &(Self::attributes(server),),
        )?;
        let unlocked = unlocked.into_iter().map(|item| (item, false));
        Ok(unlocked
            .chain(locked.into_iter().map(|item| (item, true)))
            .collect())
    }

    /// The address that `item` was given for; None for one from before that was kept.
    fn address(&self, item: &OwnedObjectPath) -> Result<Option<String>> {
        let attributes: OwnedValue = call(
            &self.bus,
            item.as_str(),
            "org.freedesktop.DBus.Properties",
            "Get",
            &(ITEM, "Attributes"),
        )?;
        let mut attributes = HashMap::<String, String>::try_from(attributes)
            .map_err(|e| Error::Invalid(format!("what the keyring says of a key: {e}")))?;
        Ok(attributes.remove("address"))
    }

    /// Whether `server` may be asked, by what is kept of it. Asks nobody to unlock anything.
    pub fn standing(&self, server: &Server) -> Result<std::result::Result<(), Unsent>> {
        let kept = self.items(&kept_as(server))?.into_iter().next();
        let kept = kept.map(|(item, _)| self.address(&item)).transpose()?;
        Ok(standing(server, kept.as_ref().map(Option::as_deref)))
    }

    /// The key for `server`, if it takes one; an error if nothing may be sent there.
    pub fn get_for(&self, server: &Server) -> Result<Option<String>> {
        match self.standing(server)? {
            Ok(()) if server.key => self.get(&server.id),
            Ok(()) => Ok(None),
            Err(why @ Unsent::NoKey) => Err(Error::Invalid(why.told(server))),
            Err(why) => Err(Error::NotSent(why.told(server))),
        }
    }

    /// Keeps `key` for `server`, for the address that has now.
    pub fn set_for(&self, server: &Server, key: &str) -> Result<()> {
        let at = match standing(server, None) {
            Err(why @ (Unsent::NoAddress | Unsent::Open)) => Err(why),
            _ => origin(&server.url).ok_or(Unsent::NoAddress),
        };
        let at = at.map_err(|why| Error::Invalid(why.told(server)))?;
        self.set(&server.id, Some(&at), key)
    }

    /// The person says that `server` is where it is. A key that was given for another address isn't taken along.
    pub fn confirm(&self, server: &Server) -> Result<()> {
        if !server.key {
            return self.set_for(&confirmed(server), "-");
        }
        match self.standing(server)? {
            Ok(()) => Ok(()),
            Err(Unsent::Confirm) => match self.get(&server.id)? {
                Some(key) => self.set_for(server, &key),
                None => Err(Error::Invalid(Unsent::NoKey.told(server))),
            },
            Err(why) => Err(Error::NotSent(why.told(server))),
        }
    }

    /// Forgets all that is kept of `server`.
    pub fn forget(&self, server: &Server) -> Result<()> {
        self.delete(&server.id)?;
        self.delete(&confirmed(server).id).map(drop)
    }

    /// The key for `server`, if one is kept.
    pub fn get(&self, server: &str) -> Result<Option<String>> {
        let Some((item, locked)) = self.items(server)?.into_iter().next() else {
            return Ok(None);
        };
        if locked {
            self.unlock(&[item.as_ref()])?;
        }
        let (secret,): (Secret,) = call(
            &self.bus,
            item.as_str(),
            ITEM,
            "GetSecret",
            &(&self.session,),
        )?;
        let key = String::from_utf8(secret.2)
            .map_err(|_| Error::Invalid(format!("the key kept for {server} isn't text")))?;
        Ok(Some(key))
    }

    /// Keeps `key` for `server`, replacing the one there; for its `address` alone, if one is given.
    pub fn set(&self, server: &str, address: Option<&str>, key: &str) -> Result<()> {
        let mut attributes = Self::attributes(server);
        attributes.extend(address.map(|address| ("address", address)));
        let collection = self.default_collection()?;
        let properties: HashMap<&str, Value<'_>> = HashMap::from([
            (
                "org.freedesktop.Secret.Item.Label",
                Value::from(format!("skyarch: {server} API key")),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Value::from(attributes),
            ),
        ]);
        let secret = (
            &self.session,
            Vec::<u8>::new(),
            key.as_bytes().to_vec(),
            "text/plain; charset=utf8",
        );
        let (_, prompt): (OwnedObjectPath, OwnedObjectPath) = call(
            &self.bus,
            collection.as_str(),
            COLLECTION,
            "CreateItem",
            &(properties, secret, true),
        )?;
        self.prompt(&prompt)?;
        // One for another address isn't replaced by that.
        for (item, _) in self.items(server)? {
            if self.address(&item)?.as_deref() != address {
                self.remove(&item)?;
            }
        }
        Ok(())
    }

    fn remove(&self, item: &OwnedObjectPath) -> Result<()> {
        let prompt: OwnedObjectPath = call(&self.bus, item.as_str(), ITEM, "Delete", &())?;
        self.prompt(&prompt).map(drop)
    }

    /// The secret that seals skyarch's own file `name`, or `made`, which is kept from then on. Never asks the person
    /// for anything: `None` where the keyring is locked.
    pub fn seal(&self, name: &str, made: &str) -> Result<Option<String>> {
        let attributes = HashMap::from([("xdg:schema", SEAL_SCHEMA), ("file", name)]);
        let (unlocked, locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
            call(&self.bus, PATH, SECRETS, "SearchItems", &(&attributes,))?;
        if let Some(item) = unlocked.first() {
            let (secret,): (Secret,) = call(
                &self.bus,
                item.as_str(),
                ITEM,
                "GetSecret",
                &(&self.session,),
            )?;
            return Ok(String::from_utf8(secret.2).ok());
        }
        if !locked.is_empty() {
            return Ok(None);
        }
        let collection: OwnedObjectPath =
            call(&self.bus, PATH, SECRETS, "ReadAlias", &("default",))?;
        if collection.as_str() == "/" {
            return Ok(None);
        }
        let properties: HashMap<&str, Value<'_>> = HashMap::from([
            (
                "org.freedesktop.Secret.Item.Label",
                Value::from(format!("skyarch: seal of {name}")),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Value::from(attributes),
            ),
        ]);
        let secret = (
            &self.session,
            Vec::<u8>::new(),
            made.as_bytes().to_vec(),
            "text/plain; charset=utf8",
        );
        let (item, _): (OwnedObjectPath, OwnedObjectPath) = call(
            &self.bus,
            collection.as_str(),
            COLLECTION,
            "CreateItem",
            &(properties, secret, false),
        )?;
        // A locked one answers with a prompt instead, which isn't shown.
        Ok((item.as_str() != "/").then(|| made.to_owned()))
    }

    /// Forgets the key for `server`. Returns whether there was one.
    pub fn delete(&self, server: &str) -> Result<bool> {
        let items = self.items(server)?;
        for (item, _) in &items {
            self.remove(item)?;
        }
        Ok(!items.is_empty())
    }

    /// The default collection, unlocked; made (with the service's prompt) if there is none.
    fn default_collection(&self) -> Result<OwnedObjectPath> {
        let path: OwnedObjectPath = call(&self.bus, PATH, SECRETS, "ReadAlias", &("default",))?;
        let path = if path.as_str() == "/" {
            let properties: HashMap<&str, Value<'_>> = HashMap::from([(
                "org.freedesktop.Secret.Collection.Label",
                Value::from("Login"),
            )]);
            let (made, prompt): (OwnedObjectPath, OwnedObjectPath) = call(
                &self.bus,
                PATH,
                SECRETS,
                "CreateCollection",
                &(properties, "default"),
            )?;
            match self.prompt(&prompt)? {
                Some(result) => OwnedObjectPath::try_from(result)?,
                None => made,
            }
        } else {
            path
        };
        self.unlock(&[path.as_ref()])?;
        Ok(path)
    }

    fn unlock(&self, objects: &[ObjectPath<'_>]) -> Result<()> {
        let (_, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
            call(&self.bus, PATH, SECRETS, "Unlock", &(objects,))?;
        self.prompt(&prompt)?;
        Ok(())
    }

    /// Shows the service's prompt if it asks for one, and waits for the answer: its result, or
    /// None when there was no prompt. A dismissed prompt is an error.
    fn prompt(&self, prompt: &ObjectPath<'_>) -> Result<Option<OwnedValue>> {
        if prompt.as_str() == "/" {
            return Ok(None);
        }
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(PROMPT)?
            .member("Completed")?
            .path(prompt.clone())?
            .build();
        let signals = MessageIterator::for_match_rule(rule, &self.bus, Some(4))?;
        let _: () = call(&self.bus, prompt.as_str(), PROMPT, "Prompt", &("",))?;

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Some(message) = signals.into_iter().next() {
                let answer = message
                    .map_err(Error::from)
                    .and_then(|m| Ok(m.body().deserialize::<(bool, OwnedValue)>()?));
                let _ = tx.send(answer);
            }
        });
        match rx.recv_timeout(PROMPT_TIMEOUT) {
            Ok(answer) => {
                let (dismissed, result) = answer?;
                if dismissed {
                    Err(Error::Invalid("the keyring prompt was dismissed".into()))
                } else {
                    Ok(Some(result))
                }
            }
            Err(_) => {
                // Take the dialog away rather than leave it waiting for no one.
                let _: Result<()> = call(&self.bus, prompt.as_str(), PROMPT, "Dismiss", &());
                Err(Error::Invalid("the keyring prompt wasn't answered".into()))
            }
        }
    }
}

/// What `server` is kept as when it takes no key.
fn confirmed(server: &Server) -> Server {
    Server {
        id: format!("confirmed:{}", server.id),
        ..server.clone()
    }
}

/// Under which name something is kept of `server`.
fn kept_as(server: &Server) -> String {
    match server.key {
        true => server.id.clone(),
        false => confirmed(server).id,
    }
}

/// Calls a Secret Service method and reads its reply.
fn call<B, R>(bus: &Connection, path: &str, interface: &str, method: &str, body: &B) -> Result<R>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    let reply = bus
        .call_method(Some(SERVICE), path, Some(interface), method, body)
        .map_err(|e| match e {
            zbus::Error::MethodError(name, detail, _)
                if name.as_str().ends_with("ServiceUnknown") =>
            {
                Error::Invalid(format!(
                    "no keyring is running (the Secret Service, as gnome-keyring provides){}",
                    detail.map(|d| format!(": {d}")).unwrap_or_default()
                ))
            }
            e => e.into(),
        })?;
    Ok(reply.body().deserialize()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Api;

    /// In a home and on a bus of its own (`SKYARCH_TEST_KEYRING`), never the person's:
    /// `spikes/shared-models/keyring.sh`.
    #[test]
    #[ignore = "needs a keyring of its own"]
    fn a_real_keyring_keeps_the_address_with_the_key() {
        assert!(std::env::var_os("SKYARCH_TEST_KEYRING").is_some());
        let keyring = Keyring::open().unwrap();
        let server = |url: &str, key: bool| Server {
            id: "lab".into(),
            api: Api::OpenAi,
            url: url.into(),
            bare: false,
            key,
        };
        let (here, there) = (server("https://a", true), server("https://b", true));
        let sent = |server: &Server| keyring.get_for(server).ok().flatten();
        assert!(matches!(keyring.get_for(&here), Err(Error::Invalid(_))));
        // As it was kept before, until the person confirms it.
        keyring.set("lab", None, "made-up-1").unwrap();
        assert!(matches!(keyring.get_for(&here), Err(Error::NotSent(_))));
        keyring.confirm(&here).unwrap();
        assert_eq!(sent(&here).as_deref(), Some("made-up-1"));
        assert_eq!(keyring.items("lab").unwrap().len(), 1);
        // Elsewhere it needs to be given again; to confirm isn't enough.
        assert!(matches!(keyring.get_for(&there), Err(Error::NotSent(_))));
        assert!(keyring.confirm(&there).is_err());
        assert_eq!(sent(&there), None);
        keyring.set_for(&there, "made-up-2").unwrap();
        assert_eq!(keyring.items("lab").unwrap().len(), 1);
        assert_eq!(sent(&there).as_deref(), Some("made-up-2"));
        assert_eq!(sent(&here), None);
        // Without a key.
        let open = server("https://b", false);
        assert!(keyring.get_for(&open).is_err());
        keyring.confirm(&open).unwrap();
        assert_eq!(keyring.get_for(&open).unwrap(), None);
        assert!(keyring.get_for(&server("https://a", false)).is_err());
        keyring.forget(&there).unwrap();
        assert!(keyring.get_for(&open).is_err() && keyring.get_for(&there).is_err());
        assert!(!keyring.delete("lab").unwrap());
        // A key from before, of a service that was named so.
        keyring.set(crate::GEMINI, None, "made-up-3").unwrap();
        let google = crate::Catalog::default().server(crate::GEMINI).unwrap();
        assert!(keyring.get_for(&google).is_err() && keyring.confirm(&google).is_err());
    }
}
