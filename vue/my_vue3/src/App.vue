<template>
<div id="app">
  <h1>Hello App!</h1>
  <p>
    <RouterLink to="/path">首页</RouterLink>
    <RouterLink :to="{path:'/about'}">关于</RouterLink>
    <RouterLink :to="{name:'news'}">帮助</RouterLink>
  </p>
</div>
<div id="content">
  <RouterView/>
</div>
</template>
<script setup lang="ts">

</script>

<style scoped>
  a{
    margin: 10px;
  }
  .content{
    background: yellowgreen;
    widows:10px;
    height: 400px;
    border: 1cap;
    border-radius: 10px;
  }
</style>
