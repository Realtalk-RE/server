use uuid::{Uuid, uuid};

const CLERK_NAMESPACE: Uuid = uuid!("9d6e4b8a-7c1f-4a3d-9e2b-5f6a7b8c9d0e");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub user_id: Uuid,
    pub clerk_user_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
    pub verified_emails: Vec<String>,
    pub image_url: String,
}

#[derive(Debug, Clone)]
pub struct Account {
    pub id: Uuid,
    pub clerk_user_id: String,
}

pub fn deterministic_id(clerk_user_id: &str) -> Option<Uuid> {
    (!clerk_user_id.is_empty()).then(|| Uuid::new_v5(&CLERK_NAMESPACE, clerk_user_id.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_id_matches_the_go_server() {
        assert_eq!(
            deterministic_id("clerk-user").unwrap().to_string(),
            "e8d4d9be-2a10-5ecb-a23a-1a2d3b3a52d9"
        );
        assert_ne!(deterministic_id("clerk-user"), deterministic_id("another"));
        assert_eq!(deterministic_id(""), None);
    }
}
