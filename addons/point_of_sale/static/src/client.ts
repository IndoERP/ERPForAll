/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { registerClientAction } from "@erpforall/client";
import { ensurePosTranslations } from "./i18n.js";
import { terminal } from "./terminal.js";

ensurePosTranslations();
registerClientAction("point_of_sale.terminal", { create: terminal });
