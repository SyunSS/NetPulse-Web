import { createApp } from 'vue'
import { createPinia } from 'pinia'
import App from './App.vue'
import router from './router'
import './assets/styles/tokens.css'
import './assets/styles/components.css'
import './assets/styles/pages.css'
import './assets/styles/app.css'
import './assets/styles/journal.css'
import { usePrefsStore } from './stores/prefs'

const app = createApp(App)
const pinia = createPinia()
app.use(pinia)
app.use(router)
usePrefsStore(pinia)
app.mount('#app')
