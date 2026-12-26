use std::{io, path::Path};

use windows::{
    Win32::{
        NetworkManagement::WindowsFirewall::{INetFwPolicy2, INetFwRule, NetFwPolicy2},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            Ole::IEnumVARIANT,
            Variant::{VARIANT, VT_DISPATCH, VariantClear},
        },
    },
    core::{BSTR, Interface},
};

use crate::com::Apartment;

pub struct MovedRules {
    rules: Vec<(INetFwRule, BSTR)>,
    applied: usize,
    destination: BSTR,
    _apartment: Apartment,
}

impl MovedRules {
    pub fn prepare(previous: &Path, destination: &Path) -> io::Result<Self> {
        let apartment = Apartment::enter()?;

        let destination = destination.join("bin").join("pc-manager-session.exe");
        let rules = matching_rules(&enumerate_rules(&apartment)?, previous)?;
        Ok(Self {
            rules,
            applied: 0,
            destination: BSTR::from(destination.to_string_lossy().as_ref()),
            _apartment: apartment,
        })
    }

    #[allow(unsafe_code)]
    pub fn apply(&mut self) -> io::Result<()> {
        for (rule, _) in &self.rules {
            // Change only the executable path of a matching policy rule.
            unsafe { rule.SetApplicationName(&self.destination) }.map_err(io::Error::other)?;
            self.applied += 1;
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    pub fn restore(&mut self) -> io::Result<()> {
        while self.applied != 0 {
            let (rule, previous) = &self.rules[self.applied - 1];
            // Restore the exact previous path before attempting the earlier changes.
            unsafe { rule.SetApplicationName(previous) }.map_err(io::Error::other)?;
            self.applied -= 1;
        }
        Ok(())
    }
}

#[allow(unsafe_code)]
fn enumerate_rules(_apartment: &Apartment) -> io::Result<IEnumVARIANT> {
    // COM is initialized and the enumerator returns owned rule interfaces.
    unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)
            .map_err(io::Error::other)?;
        policy
            .Rules()
            .and_then(|rules| rules._NewEnum())
            .and_then(|items| items.cast())
            .map_err(io::Error::other)
    }
}

#[allow(unsafe_code)]
fn matching_rules(
    enumerator: &IEnumVARIANT,
    previous: &Path,
) -> io::Result<Vec<(INetFwRule, BSTR)>> {
    let mut matched = Vec::new();
    while let Some(item) = RuleVariant::next(enumerator)? {
        let Some(rule) = item.rule().map_err(io::Error::other)? else {
            continue;
        };
        // The typed interface owns its reference independently of the VARIANT.
        let application = unsafe { rule.ApplicationName() }.map_err(io::Error::other)?;
        if application
            .to_string()
            .eq_ignore_ascii_case(&previous.to_string_lossy())
        {
            matched.push((rule, application));
        }
    }
    Ok(matched)
}

struct RuleVariant(VARIANT);

impl RuleVariant {
    #[allow(unsafe_code)]
    fn next(enumerator: &IEnumVARIANT) -> io::Result<Option<Self>> {
        let mut item = RuleVariant(VARIANT::default());
        let mut fetched = 0;
        // The VARIANT is initialized and has space for one result.
        unsafe { enumerator.Next(std::slice::from_mut(&mut item.0), &raw mut fetched) }
            .ok()
            .map_err(io::Error::other)?;
        Ok((fetched != 0).then_some(item))
    }

    #[allow(unsafe_code)]
    fn rule(&self) -> windows::core::Result<Option<INetFwRule>> {
        // Access the dispatch member only when the variant carries that type.
        unsafe {
            let value = &*self.0.Anonymous.Anonymous;
            if value.vt != VT_DISPATCH {
                return Ok(None);
            }
            value
                .Anonymous
                .pdispVal
                .as_ref()
                .map(Interface::cast)
                .transpose()
        }
    }
}

impl Drop for RuleVariant {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // Release the VARIANT's dispatch reference before uninitializing COM.
        let _ = unsafe { VariantClear(&raw mut self.0) };
    }
}
