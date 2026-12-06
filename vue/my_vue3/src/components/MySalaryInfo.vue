<template>
  <div>
    姓名:<input v-model="username"/><br/>
    薪水:<input type="number" v-model="salary"/>
  </div>
</template>

<script lang="ts">
export default {
    name:"MySalaryInfo"
  }
</script>

<script setup lang="ts">
import { ref } from 'vue';
const username = ref("fda")
const salary = ref(15000)

defineExpose({ username, salary })
defineProps({"salary"})
</script>
