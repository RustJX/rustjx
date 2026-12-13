// No network grant. Simulate only the provider responses in this test.
globalThis.fetch = async (input, init) => {
  const request = new Request(input, init);
  switch (request.url) {
    case "https://github.com/login/oauth/access_token":
      return Response.json({access_token:"test-access-token",token_type:"bearer",scope:"read:user,user:email"});
    case "https://api.github.com/user":
      return Response.json({id:42,login:"tester",name:"Test Account",email:"tester@example.com"});
    case "https://api.github.com/user/emails":
      return Response.json([{email:"tester@example.com",primary:true,verified:true}]);
    default:
      throw new Error("Unexpected provider endpoint");
  }
};
