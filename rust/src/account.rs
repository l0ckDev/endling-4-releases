use anyhow::{Result, ensure};
use mc_launcher_core::account::Account;

pub fn offline(name: &str) -> Result<Account> {
    let name = name.trim();
    ensure!(
        (3..=16).contains(&name.len())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
        "Enter 3 to 16 letters, numbers, or underscores."
    );
    // Match Java's name-based UUID for an offline profile.
    let mut id = md5::compute(format!("OfflinePlayer:{name}"));
    id[6] = (id[6] & 0x0f) | 0x30;
    id[8] = (id[8] & 0x3f) | 0x80;
    Ok(Account::Offline {
        username: name.to_owned(),
        uuid: format!("{id:x}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_name_uses_the_minecraft_uuid() -> Result<()> {
        assert_eq!(
            offline(" Steve ")?.uuid(),
            "5627dd98e6be3c21b8a8e92344183641"
        );
        assert!(offline("a b").is_err());
        assert!(offline("01234567890123456").is_err());
        Ok(())
    }
}
