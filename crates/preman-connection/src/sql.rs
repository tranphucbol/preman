use std::fmt;

use serde::{Deserialize, Serialize};

/// A database: one url, which a run hands to the driver of its scheme (record 131).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqlConnection {
    pub url: String,
}

impl SqlConnection {
    pub(crate) fn texts_mut(&mut self) -> Vec<(&'static str, &mut String)> {
        vec![("url", &mut self.url)]
    }
}

impl fmt::Debug for SqlConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqlConnection")
            .field("url", &crate::url_login::masked(&self.url))
            .finish()
    }
}
