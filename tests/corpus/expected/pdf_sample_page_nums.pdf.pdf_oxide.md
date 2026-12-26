<!-- docler:page_break {"next_page":1} -->

process engine. This diagram is useful, if you want to scope the process, get a basic understanding of the flow, and talk

about the main steps, but not if you want to dig into the details for discussing process improvements or even software

driven support of the process.

**6.2 Detailed Collaboration and Choreography**

We can take a closer look at the ping-pong-game of account manager, support agents and software developer by

switching from a single-pool-model to a collaboration diagram, as shown above. We can now see some more details

about the particular processes each participant fulfills, e.g., the dialogue between the account manager and the customer

for clarifying the customer's problem, or the fact that the 2nd level support agent will insert a request for a feature in the

BPMN 2.0 by Example, Version 1.0 **9**

**Figure 6.2: Incident Management as detailed collaboration**

VIP customer

Key account manager 1st Level Support Agent

issue

Handle 1st

level issue

Provide

feedback for

account

manager 2nd level support agent

Ticket

received

Handle 2nd

level issue

Unsure?

Provide

feedback for 1st level

support

Ask developer

Software developer

Request from

support

Examine

problem

Provide

feedback for 2nd level

support

no

yes

Customer has

a problem

Get problem

description

Can handle

It myself?

Explain

solution

Ask 1st level

support

Answer

received

no

yes

Sometimes opinion

of development is

needed

Result?

Issue

resolved

Ask 2nd level

support

Answer

recevied 2nd level

issue

Answer

received

Result?

Issue

resolved

Insert into

product

backlog

Fix in

Next release

Some issues cannot

get fixed right now

but should be fixed

in next release


<!-- docler:page_break {"next_page":2} -->

product backlog, if the current release of the software product cannot cover the customer's demand satisfactorily. We

have also specified each task as manual, which means that we still think of the processes as completely human-driven

with no process engine involved. This could hypothetically be the As-Is-state of the incident management before the

introduction of a process engine. The next step could be to define whether we want to drive the complete collaboration by

a process engine, or only parts of it. But before we discuss that matter, we can have a look at an other way of modeling

such a ping-pong-game, the choreography diagram shown below. This diagram only shows the tasks that are dedicated to

the communication between the different process participants, hiding all internal steps, e.g., the task that inserts a new

entry into the product backlog. Note that the diagrams shown in Figure 6.1 and 6.2 have no formal connection between

each other, whereas the Figure 6.2 and 6.3 have the exact same semantic model behind them and just provide different

views on it. See also Annex A for an XML serialization of the underlying semantic model.

**10** BPMN 2.0 by Example, Version 1.0

**Figure 6.3: Incident Management as choreography**

Key Account Manager

VIP customer

answers

questions

Get problem

description

Key Account Manager

VIP customer

solution

Explain solution 1st level support agent

Key Account Manager

issue

Ask 1st level support

2nd level support agent

1st level support agent

issue

Ask 2nd level support

Software developer

2nd level support agent

issue

Ask developer

2nd level support agent

1st level support agent

feedback

Provide feedback for 1st

level support 1st level support agent

Key account manager

feedback

Provide feedback for

account manager

Can handle myself?

Result?

yes

Issue

resolved

2nd level

issue

Unsure?

no

Software developer

2nd level support agent

feedback

Provide feedback for 2nd

level support

yes

no

Key Account Manager

VIP customer

problem

Customer Has a

Problem


<!-- docler:page_break {"next_page":3} -->

**6.3 Human-driven vs. system-driven control flows**

If we imagine we are realizing a project for automating the incident management process, we could now decide which

parts of it should be actually executed in a process engine, and which parts should remain human-driven. In this scenario

we decided that the account manager should not be bothered with web forms or task lists, he should just send an email if

he wants to report a customer's problem, and receive an email when the process has completed. The same idea applies for

the software developer: Let us assume the 2nd level support agent sits in the same room as the developers. Maybe it is

more efficient if the support agent just walks over to the developer and talks about the issue, rather than playing some

time consuming ping-pong-game with task assignments. Therefore, we want to keep this part of the incident management

human driven as well: no process engine driving the collaboration between 2nd level support and software developers. But

BPMN 2.0 by Example, Version 1.0 **11**

**Figure 6.4: Incident Management with human-driven and system-driven pools**

VIP customer

Key account manager

Trouble Ticket System 1st level support

2nd level support

Issue

received

Open ticket

edit 1st level ticket

Result?

Send mail to

account

manager

Close ticket

edit 2nd level ticket

Result?

Insert issue

into product

backlog 1st Level Support Agent

Ticket

received

Classify ticket

Handle 1st

level issue

Document 1st

level result 2nd level support agent

Ticket

received

Handle 2nd

level issue

Unsure?

Document 2nd

level result

Ask developer

Software developer

Request from

support

Examine

problem

Provide

feedback for 2nd level

support

no

yes

Issue resolved 2nd level issue

Issue resolved

Fix in

Next release

Customer has

a problem

Get problem

description

Can handle

myself?

Explain

solution

Send mail to

support system

Answer

received

no

yes

Sometimes opinion

of development is

needed

