// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shared attribution labels. Business records keep their own company access policy.

use erp_sdk::prelude::*;

erp_sdk::addon!(name = "utm", depends = ["base"]);

#[model(
    name = "utm.source", description = "UTM Source", order = "name, id",
    constraints = [("_name_present", "CHECK (btrim(name) <> '')", "Enter a source name.")],
    unique_indexes = [("_name_unique", "(lower(btrim(name)))", "This source name already exists.")]
)]
pub struct UtmSource {
    #[field(char, required = true, size = 128)]
    pub name: Option<Arc<str>>,
    #[field(boolean, default = true)]
    pub active: bool,
}

#[model(
    name = "utm.medium", description = "UTM Medium", order = "name, id",
    constraints = [("_name_present", "CHECK (btrim(name) <> '')", "Enter a medium name.")],
    unique_indexes = [("_name_unique", "(lower(btrim(name)))", "This medium name already exists.")]
)]
pub struct UtmMedium {
    #[field(char, required = true, size = 128)]
    pub name: Option<Arc<str>>,
    #[field(boolean, default = true)]
    pub active: bool,
}

#[model(
    name = "utm.campaign", description = "UTM Campaign", order = "name, id",
    constraints = [("_name_present", "CHECK (btrim(name) <> '')", "Enter a campaign name.")],
    unique_indexes = [("_name_unique", "(lower(btrim(name)))", "This campaign name already exists.")]
)]
pub struct UtmCampaign {
    #[field(char, required = true, size = 128)]
    pub name: Option<Arc<str>>,
    #[field(boolean, default = true)]
    pub active: bool,
}

/// Reference stored catalog rows so reports group repeated publications under the same label.
#[model(
    name = "utm.mixin",
    description = "Campaign Attribution",
    kind = "abstract"
)]
pub struct UtmMixin {
    #[field(
        many2one,
        comodel = "utm.source",
        ondelete = "restrict",
        index = true,
        string = "Source"
    )]
    pub source_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "utm.medium",
        ondelete = "restrict",
        index = true,
        string = "Medium"
    )]
    pub medium_id: Option<RecId>,
    #[field(
        many2one,
        comodel = "utm.campaign",
        ondelete = "restrict",
        index = true,
        string = "Campaign"
    )]
    pub campaign_id: Option<RecId>,
}
