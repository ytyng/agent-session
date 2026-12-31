import { mount } from 'svelte';
import { view } from './api';
import './app.css';
import Cwd from './Cwd.svelte';
import Local from './Local.svelte';

const target = document.getElementById('app')!;
view().then((name) => mount(name === 'local' ? Local : Cwd, { target }));
