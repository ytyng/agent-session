import { mount } from 'svelte';
import './app.css';
import Cwd from './Cwd.svelte';

mount(Cwd, { target: document.getElementById('app')! });
