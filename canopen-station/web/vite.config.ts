import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// 开发时把 /ws 和 /healthz 代理到 station-core，前端代码里不写死后端地址。
// 生产环境由 core 直接托管静态资源，或经反向代理，同样走同源路径。
export default defineConfig({
  plugins: [react()],
  server: {
    host: '127.0.0.1',
    port: 5173,
    proxy: {
      '/ws': { target: 'ws://127.0.0.1:8787', ws: true },
      '/api': { target: 'http://127.0.0.1:8787', changeOrigin: true },
      '/healthz': { target: 'http://127.0.0.1:8787', changeOrigin: true },
    },
  },
})
