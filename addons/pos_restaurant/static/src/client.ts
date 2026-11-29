/*! SPDX-License-Identifier: MIT OR Apache-2.0 */
import { registerClientAction } from "@erpforall/client";
import { restaurantTerminal } from "./terminal.js";

registerClientAction("pos_restaurant.terminal", { create: restaurantTerminal });
