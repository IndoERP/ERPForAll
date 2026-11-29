/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { registerClientAction } from "@erpforall/client";
import "./staffing.js";
import { conversation, tickets } from "./portal.js";

registerClientAction("helpdesk.my_tickets", { create: tickets });
registerClientAction("helpdesk.public_conversation", { create: conversation });
