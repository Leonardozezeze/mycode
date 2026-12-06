import './assets/main.css'

import { createApp } from 'vue'
import App from './App.vue'
import { createRouter, createWebHistory } from 'vue-router'
import HomePage from '@/pages/HomePage.vue'
import AboutPage from '@/pages/AboutPage.vue'
import NewsPage from '@/pages/NewsPage.vue'
const routes = [
  {path:"/home",component:HomePage},
  {path:"/about",component:AboutPage},
  { path: "/news", component: NewsPage, name:'news' },
]//配置路由规则
const router = createRouter({
  history: createWebHistory(),//路由工作模式
  routes
})
const app = createApp(App)
app.use(router)
app.mount('#app')
