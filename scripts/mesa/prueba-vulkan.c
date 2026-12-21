// ¿el controlador Vulkan del chip simulado carga, compila un sombreador de cómputo y acepta el trabajo?
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <vulkan/vulkan.h>
#define CK(x) do{VkResult r_=(x);if(r_){printf("FALLO %s = %d\n",#x,r_);return 1;}}while(0)
int main(int c,char**v){
 VkApplicationInfo ai={.sType=VK_STRUCTURE_TYPE_APPLICATION_INFO,.apiVersion=VK_API_VERSION_1_1};VkInstanceCreateInfo ii={.sType=VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,.pApplicationInfo=&ai};VkInstance I;CK(vkCreateInstance(&ii,0,&I));
 VkPhysicalDevice P[8],p=0;uint32_t n=8;CK(vkEnumeratePhysicalDevices(I,&n,P));VkPhysicalDeviceProperties q;
 for(uint32_t i=0;i<n;i++){vkGetPhysicalDeviceProperties(P[i],&q);if(q.vendorID==0x8086){p=P[i];break;}}
 if(!p){puts("FALLO: no hay Intel");return 1;}printf("%s, Vulkan %u.%u\n",q.deviceName,VK_API_VERSION_MAJOR(q.apiVersion),VK_API_VERSION_MINOR(q.apiVersion));
 float pr=1;VkDeviceQueueCreateInfo qi={.sType=VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,.queueCount=1,.pQueuePriorities=&pr};VkDeviceCreateInfo di={.sType=VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,.queueCreateInfoCount=1,.pQueueCreateInfos=&qi};VkDevice D;CK(vkCreateDevice(p,&di,0,&D));
 FILE*f=fopen(v[1],"rb");static uint32_t code[65536];size_t len=fread(code,1,sizeof code,f);
 VkShaderModuleCreateInfo mi={.sType=VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,.codeSize=len,.pCode=code};VkShaderModule M;CK(vkCreateShaderModule(D,&mi,0,&M));
 VkDescriptorSetLayoutBinding b={0,VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,1,VK_SHADER_STAGE_COMPUTE_BIT,0};VkDescriptorSetLayoutCreateInfo li={.sType=VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,.bindingCount=1,.pBindings=&b};VkDescriptorSetLayout L;CK(vkCreateDescriptorSetLayout(D,&li,0,&L));
 VkPipelineLayoutCreateInfo pi={.sType=VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,.setLayoutCount=1,.pSetLayouts=&L};VkPipelineLayout Y;CK(vkCreatePipelineLayout(D,&pi,0,&Y));
 VkComputePipelineCreateInfo ci={.sType=VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,.stage={.sType=VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,.stage=VK_SHADER_STAGE_COMPUTE_BIT,.module=M,.pName="main"},.layout=Y};VkPipeline Z;CK(vkCreateComputePipelines(D,0,1,&ci,0,&Z));
 VkCommandPoolCreateInfo oi={.sType=VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};VkCommandPool O;CK(vkCreateCommandPool(D,&oi,0,&O));VkCommandBufferAllocateInfo xi={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,.commandPool=O,.commandBufferCount=1};VkCommandBuffer C;CK(vkAllocateCommandBuffers(D,&xi,&C));
 VkCommandBufferBeginInfo gi={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};CK(vkBeginCommandBuffer(C,&gi));vkCmdBindPipeline(C,VK_PIPELINE_BIND_POINT_COMPUTE,Z);CK(vkEndCommandBuffer(C));
 VkQueue Q;vkGetDeviceQueue(D,0,0,&Q);VkSubmitInfo si={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO,.commandBufferCount=1,.pCommandBuffers=&C};CK(vkQueueSubmit(Q,1,&si,0));puts("VK_BIEN");return 0;}
