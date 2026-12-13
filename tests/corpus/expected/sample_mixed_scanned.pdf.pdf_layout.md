<!-- docler:page_break {"next_page":1} -->

```text
process engine. This diagram is useful, if you want to scope the process, get a basic understanding of the flow, and talk
about the main steps, but not if you want to dig into the details for discussing process improvements or even software
driven support of the process.

6.2              Detailed Collaboration and Choreography

                                                                                                             Explain
                                                                        yes
                                                                                                             solution
                                                                                            Answer
                                                                                         received

                     Get problem                                          Ask 1st level
                                                     no
                      description                                           support

      Customer has
                                      Can handle
       a problem
                                      It myself?

                                     Result?
                                                                                           Provide
                     Handle 1st                    Issue                                feedback for
                     level issue
                                                 resolved                                  account
                                                                            Answer        manager
          issue
                                    2nd level                               recevied
                                      issue
                                                           Ask 2nd level
                                                             support

                                                                                                  Result?
                                         Unsure?
                                                                                                                           Provide
                      Handle 2nd                                                                               Issue    feedback for
                                                      no
                      level issue                                                                            resolved     1st level
                                                                                                                           support
         Ticket
        received                            yes
                                                                        Answer                     Fix in
                                                                        received                Next release
                                                                                                             Insert into
                                                                                                             product
                                                                                                                      Some issues cannot
                                                                                                             backlog
                  Sometimes opinion                       Ask developer                                               get fixed right now
                  of development is                                                                                   but should be fixed
                  needed                                                                                              in next release

                                                  Provide
                        Examine                feedback for
                        problem                  2nd level
                                                  support
     Request from
       support

Figure 6.2: Incident Management as detailed collaboration

We can take a closer look at the ping-pong-game of account manager, support agents and software developer by
switching from a single-pool-model to a collaboration diagram, as shown above. We can now see some more details
about the particular processes each participant fulfills, e.g., the dialogue between the account manager and the customer
for clarifying the customer's problem, or the fact that the 2nd level support agent will insert a request for a feature in the

BPMN 2.0 by Example, Version 1.0                                                                                                          9

Software developer                       2nd level support agent                            1st Level Support Agent                                  Key account manager                        VIP customer
```

<!-- docler:page_break {"next_page":2} -->


