import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { LocalApp } from "#ui/local-app";

const root = document.getElementById("root");
if (root) createRoot(root).render(<StrictMode><LocalApp /></StrictMode>);
