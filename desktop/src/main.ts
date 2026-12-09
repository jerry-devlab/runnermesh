import { mount } from 'svelte'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import App from './App.svelte'
import Tray from './Tray.svelte'
import './app.css'

mount(getCurrentWebviewWindow().label === 'tray' ? Tray : App, { target: document.getElementById('app')! })
