import { Component } from "../core/component";
import "./discovery.css";

export class Discovery extends Component {}

if (!customElements.get("discovery-block")) {
  customElements.define("discovery-block", Discovery);
}